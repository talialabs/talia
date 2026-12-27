//! Has the server drive a page of this computer's web engine, as it drives one of Chromium's.
//!
//! The server's browser code speaks Chromium's DevTools protocol (`talia-preview`). Here its words
//! become the few things an engine does ([`Order`]), what the engine says ([`Heard`]) becomes the
//! events of that protocol, and `driver/page.js`, which runs in a world of its own in every frame,
//! does what is done in a page. The page cannot reach that world.
//!
//! Only what the server needs is understood, and all else is refused: an order is for this page
//! alone, and none names an address that is not of the web, or another tab. Files it names for a page
//! to be given and a folder for what a page downloads (`driver/files.rs`).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

mod drags;
mod files;
mod films;
mod keys;
#[cfg(test)]
mod tests;

pub use files::Came;
pub use films::Film;
pub use keys::{Key, MacEdit};

/// For every frame, in the world [`WORLD`], when its document begins.
pub const PAGE: &str = include_str!("driver/page.js");
/// For every frame, in the page's own world, when its document begins.
pub const CONSOLE: &str = include_str!("driver/console.js");
const RUN: &str = include_str!("driver/run.js");
/// The world of [`PAGE`], and the name under which it finds the engine there.
pub const WORLD: &str = "talia-driver";
pub const PORT: &str = "taliaDriver";

const MAIN: &str = "main";
const SESSION: &str = "page";
/// A document that is to come is waited for so long.
const COMES: Duration = Duration::from_secs(5);
/// So long may a frame take to say where it is; one that does not is left out.
const PLACED: Duration = Duration::from_millis(500);
/// So long may a page take until it counts as stuck.
const STUCK: Duration = Duration::from_secs(1);
/// After an order to go somewhere, for the engine to begin.
const BEGINS: Duration = Duration::from_secs(2);
const MOST_FRAMES: usize = 500;
/// Nodes of one document: the browser's number of a node has its document's in it.
const NODES: i64 = 1 << 24;

const NO_CONTEXT: &str = "Cannot find context with specified id";
/// Where Chromium is when a page did not load.
const FAILED: &str = "chrome-error://chromewebdata/";
const NO_FRAME: &str = "No frame for given id found";
const DESTROYED: &str = "Execution context was destroyed.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Move,
    Down,
    Up,
}

/// The pointer, where the page counts from: its own corner, before the zoom.
#[derive(Clone, Debug, PartialEq)]
pub struct Pointer {
    pub press: Press,
    pub x: f64,
    pub y: f64,
    /// As the web numbers them: the left one, the middle one, the right one.
    pub button: u8,
    /// Those that are held, a bit each: left, right, middle.
    pub buttons: u8,
    pub clicks: u32,
    pub modifiers: u8,
}

/// What the engine is to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// The answer to [`Heard::Said`] of this number.
    Reply(u64, String),
    /// The body of an asynchronous function for the page's own world, which returns a text.
    Run(u64, String),
    Pointer(Pointer),
    Key(Key),
    /// What the page shows, as a PNG.
    Picture(u64),
    Go(String),
    Back,
    Forward,
    Stop,
    Reload {
        is_hard: bool,
    },
    /// The answer to what the page asks the person.
    Answer(bool, String),
    /// No files for the picker that the page has open.
    NoFiles,
    /// Ends the page's process, which holds on to a script.
    Kill,
    /// Something with the recording of the page, which the app makes ([`Driver::filmed`]).
    Film(u64, Film),
}

/// What the engine says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Words of [`PAGE`], which are to be answered by this number.
    Said(u64, String),
    Ran(u64, Result<String, String>),
    /// A PNG, in base64.
    Pictured(u64, Result<String, String>),
    /// What came of an [`Order::Film`].
    Filmed(u64, Result<(), String>),
    /// The page begins to load: how many loads were begun until now, and where it goes.
    Begun {
        begun: u32,
        url: String,
    },
    /// The page of that load is there.
    Came {
        begun: u32,
        url: String,
        status: Option<u16>,
        back: bool,
        forward: bool,
    },
    /// Where it is, some time after it changed.
    At {
        begun: u32,
        url: String,
        loading: bool,
        back: bool,
        forward: bool,
    },
    Failed {
        begun: u32,
        description: String,
    },
    Crashed,
    Asks {
        kind: String,
        message: String,
        default: String,
    },
    Asked,
    /// What this load leads to is a file, and is downloaded. Told before the load ends.
    Fetches(u32),
}

type Answer = Result<Value, String>;

/// A document in a frame, whose script has spoken.
struct Doc {
    /// Its script's name for it, which nobody else knows.
    of: String,
    context: i64,
    path: Vec<usize>,
    /// The size of its viewport.
    view: (f64, f64),
    url: String,
    /// Which load of the page it came with.
    load: u32,
    /// The question that is open, and what is to be its answer.
    question: Option<u64>,
    orders: Vec<Value>,
}

impl Doc {
    fn is_main(&self) -> bool {
        self.path.is_empty()
    }
}

#[derive(Default)]
struct Load {
    begun: u32,
    /// Where that one goes.
    to: String,
    /// The last one that was begun when the page's process was ended: it does not come any more.
    ended: u32,
    /// The same, where another load takes its place: what the engine still says of it is no news.
    replaced: u32,
    /// The last one whose page is there.
    came: u32,
    /// The last one whose page has said that it goes.
    left: u32,
    /// The last one that ended without a page, and why.
    lost: u32,
    why: String,
    /// The last one that turned out to be a file.
    file: u32,
    /// The last one that has loaded wholly.
    done: u32,
    url: String,
    back: bool,
    forward: bool,
}

impl Load {
    /// The last one failed: what is said of it is drawn over the page before.
    fn has_failed(&self) -> bool {
        self.lost == self.begun && self.lost > self.came && self.why != "ERR_ABORTED"
    }

    /// It is begun, and nothing has come of it yet.
    fn is_on_its_way(&self) -> bool {
        self.begun > self.came.max(self.lost)
    }
}

#[derive(Default)]
struct State {
    docs: Vec<Doc>,
    contexts: i64,
    numbers: u64,
    /// What a document was asked, by the number of the order.
    asked: HashMap<u64, (String, oneshot::Sender<Answer>)>,
    /// What the engine was asked, with whether it runs a script.
    engine: HashMap<u64, (bool, oneshot::Sender<Answer>)>,
    load: Load,
    /// Whether the page's process is being ended because it was stuck.
    kills: bool,
    /// Whether it is being looked at if the page is stuck: who goes elsewhere waits for that.
    ends: bool,
    /// How many wait so.
    leaves: usize,
    /// The page asks the person something, which holds its scripts and is not being stuck.
    asks: bool,
    files: files::Files,
    drag: Option<drags::Drag>,
    orders: VecDeque<Order>,
}

struct Shared {
    state: Mutex<State>,
    /// Told when a document comes or a load gets further.
    changed: watch::Sender<()>,
    to_server: Box<dyn Fn(String) + Send + Sync>,
    wake: Box<dyn Fn() + Send + Sync>,
    /// Held while the page is given a press or a key: the next waits for what it does.
    input: tokio::sync::Mutex<()>,
    /// The page has opened a picker that is the server's to answer.
    picks: tokio::sync::Notify,
}

/// A page that the server may drive. Its clones are the same one.
#[derive(Clone)]
pub struct Driver(Arc<Shared>);

impl fmt::Debug for Driver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

/// Tells those who wait, however the look at the page ends.
struct Ends<'a>(&'a Driver);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.lock().ends = false;
        self.0.0.changed.send_replace(());
    }
}

struct Leaves<'a>(&'a Driver);

impl<'a> Leaves<'a> {
    fn new(driver: &'a Driver) -> Self {
        driver.lock().leaves += 1;
        Self(driver)
    }
}

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        self.0.lock().leaves -= 1;
    }
}

fn refused(why: &str) -> Answer {
    Err(why.to_owned())
}

fn text<'a>(of: &'a Value, name: &str) -> &'a str {
    of[name].as_str().unwrap_or_default()
}

fn loader(load: u32) -> String {
    format!("load-{load}")
}

/// Whether only the part after the `#` is another one.
fn is_within(from: &str, to: &str) -> bool {
    let whole = |url: &str| url.split('#').next().unwrap_or_default().to_owned();
    to.contains('#') && whole(from) == whole(to)
}

impl State {
    fn number(&mut self) -> u64 {
        self.numbers += 1;
        self.numbers
    }

    fn doc(&mut self, of: &str) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|doc| doc.of == of)
    }

    fn main(&self) -> Option<&Doc> {
        let is = |doc: &&Doc| doc.is_main() && doc.load == self.load.came;
        self.docs.iter().find(is)
    }

    /// Whether scripts of a page may hold on to its process: it is there, or it says goodbye, which
    /// is also a script of its own. One that is still to come is only slow.
    fn may_hang(&self) -> bool {
        self.main().is_some() || self.load.left > 0 && self.load.left == self.load.came
    }

    /// The document is gone, and what it was asked is not answered any more.
    fn forget(&mut self, is: impl Fn(&Doc) -> bool) {
        let gone: Vec<_> = self.docs.extract_if(.., |doc| is(doc)).collect();
        for doc in gone {
            if let Some(question) = doc.question {
                self.orders.push_back(Order::Reply(question, "[]".into()));
            }
            let lost = self.asked.extract_if(|_, (of, _)| *of == doc.of);
            for (_, (_, answer)) in lost {
                let _ = answer.send(refused(DESTROYED));
            }
        }
    }

    /// Gives a document what waits for it, if it listens.
    fn hand_over(&mut self, of: &str) {
        let Some(doc) = self.doc(of) else { return };
        if doc.orders.is_empty() {
            return;
        }
        if let Some(question) = doc.question.take() {
            let orders = Value::from(std::mem::take(&mut doc.orders)).to_string();
            self.orders.push_back(Order::Reply(question, orders));
        }
    }

    fn end_scripts(&mut self, why: &str) {
        for (_, (_, answer)) in self.engine.extract_if(|_, (runs, _)| *runs) {
            let _ = answer.send(refused(why));
        }
    }
}

/// An event for the server.
fn event(method: &str, params: &Value) -> String {
    json!({ "method": method, "params": params, "sessionId": SESSION }).to_string()
}

fn load_event(load: u32, name: &str) -> String {
    let params = json!({ "frameId": MAIN, "loaderId": loader(load), "name": name, "timestamp": 0 });
    event("Page.lifecycleEvent", &params)
}

impl Driver {
    /// `to_server` takes messages of the protocol, and `wake` has [`Driver::orders`] asked for.
    pub fn new(
        to_server: impl Fn(String) + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::default(),
            changed: watch::Sender::new(()),
            to_server: Box::new(to_server),
            wake: Box::new(wake),
            input: tokio::sync::Mutex::default(),
            picks: tokio::sync::Notify::new(),
        }))
    }

    pub(super) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn says(&self, method: &str, params: &Value) {
        (self.0.to_server)(event(method, params));
    }

    /// What the engine is to do now, in this order.
    #[must_use]
    pub fn orders(&self) -> Vec<Order> {
        self.lock().orders.drain(..).collect()
    }

    fn order(&self, order: Order) {
        self.lock().orders.push_back(order);
        (self.0.wake)();
    }

    /// Answers what the server sends, a message each, until its sender is dropped.
    pub(crate) async fn run(self, mut messages: mpsc::UnboundedReceiver<String>) {
        let _served = self.serves_files();
        let mut doing = FuturesUnordered::new();
        let mut picking = FuturesUnordered::new();
        loop {
            tokio::select! {
                biased;
                message = messages.recv() => match message {
                    // Each begins in its turn, and none waits for the end of another: a dialog is
                    // answered while the press that opened it is still on.
                    Some(message) => doing.push(self.answer(message)),
                    None => return,
                },
                Some(()) = doing.next() => {}
                () = self.0.picks.notified() => picking.push(self.picked()),
                Some(()) = picking.next() => {}
            }
        }
    }

    async fn answer(&self, message: String) {
        let Ok(message) = serde_json::from_str::<Value>(&message) else {
            return;
        };
        let id = &message["id"];
        self.notes(&message);
        let answer = self
            .does(text(&message, "method"), &message["params"])
            .await;
        let mut said = match answer {
            Ok(result) => json!({ "id": id, "result": result }),
            Err(why) => json!({ "id": id, "error": { "code": -32000, "message": why } }),
        };
        if let Some(session) = message.get("sessionId") {
            said["sessionId"] = session.clone();
        }
        (self.0.to_server)(said.to_string());
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one arm for each word of the protocol"
    )]
    async fn does(&self, method: &str, given: &Value) -> Answer {
        let done = || Ok(json!({}));
        match method {
            "Target.getTargets" => Ok(json!({ "targetInfos": [{
                "targetId": MAIN, "type": "page", "title": "", "url": self.url(), "attached": true,
            }] })),
            "Target.attachToTarget" => Ok(json!({ "sessionId": SESSION })),
            // The app looks after these itself, or an engine is so from the start.
            "Target.setAutoAttach"
            | "Target.detachFromTarget"
            | "Network.enable"
            | "Runtime.enable"
            | "Log.enable"
            | "Page.setLifecycleEventsEnabled"
            | "Emulation.setFocusEmulationEnabled"
            | "Emulation.setEmulatedMedia" => done(),
            "Page.setInterceptFileChooserDialog" => {
                self.lock().files.intercepts = given["enabled"] == true;
                done()
            }
            "Browser.setDownloadBehavior" => self.downloads_into(given),
            "Browser.cancelDownload" => {
                self.gives_up(text(given, "guid"));
                done()
            }
            "DOM.setFileInputFiles" => self.gives(given).await,
            "Page.addScriptToEvaluateOnNewDocument" => Ok(json!({ "identifier": "1" })),
            // What came before it was said before it.
            "Page.enable" => {
                let _ = tokio::time::timeout(STUCK, self.settled()).await;
                done()
            }
            "Page.getFrameTree" => Ok(self.tree().await),
            "Page.createIsolatedWorld" => {
                let doc = self.frame(text(given, "frameId")).await?;
                let context = self.lock().doc(&doc).map(|doc| doc.context);
                let context = context.ok_or(NO_FRAME)?;
                Ok(json!({ "executionContextId": context }))
            }
            "Runtime.evaluate" => self.evaluate(given).await,
            "Runtime.callFunctionOn" => self.call(given).await,
            "Runtime.releaseObject" => {
                let object = &given["objectId"];
                self.ask(owner(object)?, json!({ "do": "release", "object": object }))
                    .await
                    .map(|_| json!({}))
            }
            "Runtime.addBinding" => {
                let main = self.main().await?;
                self.ask(&main, json!({ "do": "bind", "name": given["name"] }))
                    .await?;
                done()
            }
            "Runtime.terminateExecution" => {
                self.end_script().await;
                done()
            }
            "DOM.describeNode" => self.describe(&given["objectId"]).await,
            "DOM.resolveNode" => {
                let (of, number) = self.node(&given["backendNodeId"])?;
                let object = self.ask(&of, json!({ "do": "resolve", "number": number }));
                Ok(json!({ "object": object.await? }))
            }
            "DOM.getFrameOwner" => self.frame_owner(text(given, "frameId")).await,
            "DOM.getBoxModel" => {
                let (of, number) = self.node(&given["backendNodeId"])?;
                let shown = self
                    .ask(&of, json!({ "do": "box", "number": number }))
                    .await?;
                let quad = self.in_the_page(&of).await?.quad(&shown);
                Ok(json!({ "model": { "content": quad } }))
            }
            "DOM.getContentQuads" => {
                let object = &given["objectId"];
                let of = owner(object)?;
                let quads = self
                    .ask(of, json!({ "do": "quads", "object": object }))
                    .await?;
                let place = self.in_the_page(of).await?;
                let quads: Vec<_> = { quads.as_array().into_iter().flatten() }
                    .map(|quad| place.quad(quad))
                    .collect();
                Ok(json!({ "quads": quads }))
            }
            "DOM.scrollIntoViewIfNeeded" => {
                let object = &given["objectId"];
                self.ask(owner(object)?, json!({ "do": "scroll", "object": object }))
                    .await?;
                done()
            }
            "Input.dispatchMouseEvent" => self.point(given).await,
            "Input.dispatchKeyEvent" => {
                let key = Key::read(given).ok_or("There is no such key")?;
                self.input(Order::Key(key)).await
            }
            "Input.insertText" => self.insert(text(given, "text")).await,
            "Input.setInterceptDrags" => {
                self.catches_drags(given["enabled"] == true).await;
                done()
            }
            "Input.dispatchDragEvent" => self.drags(given).await,
            "Talia.startRecording" => self.films(given).await,
            "Talia.stopRecording" => self.ends_film(given).await,
            "Talia.dropRecording" => {
                self.drops_film();
                done()
            }
            "Page.captureScreenshot" => {
                let png = self.engine(false, Order::Picture).await?;
                Ok(json!({ "data": png }))
            }
            "Page.navigate" => self.navigate(text(given, "url")).await,
            "Page.reload" => {
                let is_hard = given["ignoreCache"] == true;
                self.goes(Order::Reload { is_hard }).await;
                done()
            }
            "Page.stopLoading" => {
                self.order(Order::Stop);
                done()
            }
            "Page.getNavigationHistory" => Ok(self.history()),
            "Page.navigateToHistoryEntry" => {
                let order = match given["entryId"].as_i64() {
                    Some(1) => Order::Back,
                    Some(3) => Order::Forward,
                    Some(2) => return done(),
                    _ => return refused("No entry with passed id"),
                };
                self.goes(order).await;
                done()
            }
            "Page.handleJavaScriptDialog" => {
                let words = text(given, "promptText").to_owned();
                self.order(Order::Answer(given["accept"] == true, words));
                done()
            }
            _ => Err(format!("'{method}' wasn't found")),
        }
    }

    fn url(&self) -> String {
        let state = self.lock();
        match state.load.came {
            0 => "about:blank".into(),
            _ => state.load.url.clone(),
        }
    }

    // Documents.

    /// Asks the script of a document.
    async fn ask(&self, of: &str, mut order: Value) -> Answer {
        let (answer, answered) = oneshot::channel();
        let number = {
            let mut state = self.lock();
            let number = state.number();
            order["id"] = number.into();
            let doc = state.doc(of).ok_or(NO_CONTEXT)?;
            doc.orders.push(order);
            state.asked.insert(number, (of.to_owned(), answer));
            state.hand_over(of);
            number
        };
        (self.0.wake)();
        // Nobody waits for the answer once this is dropped.
        let _forgotten = Forgotten(self, number);
        answered.await.unwrap_or_else(|_| refused(DESTROYED))
    }

    /// The main document of the page that is there.
    async fn main(&self) -> Result<String, String> {
        let mut changed = self.0.changed.subscribe();
        let comes = async {
            loop {
                {
                    let state = self.lock();
                    if let Some(main) = state.main() {
                        return Ok(main.of.clone());
                    }
                    // Nothing runs in a tab that was nowhere yet.
                    if state.load.came == 0 {
                        return Err(NO_CONTEXT.to_owned());
                    }
                }
                if changed.changed().await.is_err() {
                    return Err(NO_CONTEXT.to_owned());
                }
            }
        };
        let none = |_| Err(NO_CONTEXT.to_owned());
        tokio::time::timeout(COMES, comes)
            .await
            .unwrap_or_else(none)
    }

    async fn frame(&self, id: &str) -> Result<String, String> {
        if id == MAIN {
            return self.main().await;
        }
        let mut state = self.lock();
        let doc = state.doc(id).ok_or(NO_FRAME)?;
        Ok(doc.of.clone())
    }

    /// Asks every frame where it is now, and gives those that say it, the outer ones first.
    async fn frames(&self) -> Vec<(String, Vec<usize>)> {
        let Ok(main) = self.main().await else {
            return Vec::new();
        };
        let all: Vec<String> = self.lock().docs.iter().map(|doc| doc.of.clone()).collect();
        let asked = all.into_iter().map(|of| async move {
            let said = tokio::time::timeout(PLACED, self.ask(&of, json!({ "do": "where" }))).await;
            let said = said.ok()?.ok()?;
            let path: Option<Vec<usize>> = { said["path"].as_array()?.iter() }
                .map(|at| usize::try_from(at.as_i64()?).ok())
                .collect();
            let path = path?;
            let side = |at: usize| said["view"][at].as_f64().unwrap_or_default();
            if let Some(doc) = self.lock().doc(&of) {
                doc.path.clone_from(&path);
                doc.view = (side(0), side(1));
            }
            Some((of, path))
        });
        let mut frames: Vec<_> = { futures_util::future::join_all(asked).await.into_iter() }
            .flatten()
            // One that is left over from a page before.
            .filter(|(of, path)| !path.is_empty() || *of == main)
            .collect();
        frames.sort_by(|(_, one), (_, other)| one.cmp(other));
        frames.dedup_by(|(_, one), (_, other)| one == other);
        // None whose parent does not answer.
        let paths: Vec<_> = frames.iter().map(|(_, path)| path.clone()).collect();
        frames.retain(|(_, path)| {
            { path.split_last() }.is_none_or(|(_, above)| paths.iter().any(|one| one == above))
        });
        frames
    }

    async fn tree(&self) -> Value {
        let frames = self.frames().await;
        let state = self.lock();
        let load = &state.load;
        let url = |of: &str| {
            let doc = state.docs.iter().find(|doc| doc.of == of);
            doc.map(|doc| doc.url.clone()).unwrap_or_default()
        };
        // The deepest first, so that each is whole when it goes into its parent.
        let mut whole: Vec<(&Vec<usize>, Value)> = Vec::new();
        for (of, path) in frames.iter().rev() {
            let Some((_, above)) = path.split_last() else {
                continue;
            };
            let parent = { frames.iter() }
                .find(|(_, path)| path == above)
                .map_or(MAIN, |(of, path)| if path.is_empty() { MAIN } else { of });
            let mut inside: Vec<Value> = whole
                .extract_if(.., |(inner, _)| {
                    inner.len() == path.len() + 1 && inner.starts_with(path)
                })
                .map(|(_, tree)| tree)
                .collect();
            inside.reverse();
            let frame = json!({
                "id": of, "parentId": parent, "loaderId": of, "url": url(of),
            });
            whole.push((path, json!({ "frame": frame, "childFrames": inside })));
        }
        whole.reverse();
        let inside: Vec<Value> = whole.into_iter().map(|(_, tree)| tree).collect();
        let at = if load.came == 0 {
            "about:blank"
        } else {
            &load.url
        };
        let (at, came) = match load.has_failed() {
            true => (FAILED, load.lost),
            false => (at, load.came),
        };
        let frame = json!({ "id": MAIN, "loaderId": loader(came), "url": at });
        json!({ "frameTree": { "frame": frame, "childFrames": inside } })
    }

    fn context(&self, context: &Value) -> Result<String, String> {
        let state = self.lock();
        let doc = { state.docs.iter() }.find(|doc| Some(doc.context) == context.as_i64());
        doc.map(|doc| doc.of.clone())
            .ok_or_else(|| NO_CONTEXT.to_owned())
    }

    /// The document of a node, and its number there.
    fn node(&self, number: &Value) -> Result<(String, i64), String> {
        let number = number.as_i64().ok_or("No node with given id found")?;
        let of = self.context(&(number / NODES).into())?;
        Ok((of, number % NODES))
    }

    fn node_id(&self, of: &str, number: &Value) -> Result<Value, String> {
        let context = self.lock().doc(of).map(|doc| doc.context);
        let context = context.ok_or(NO_CONTEXT)?;
        Ok((context * NODES + number.as_i64().unwrap_or_default() % NODES).into())
    }

    async fn describe(&self, object: &Value) -> Answer {
        let of = owner(object)?;
        let said = self
            .ask(of, json!({ "do": "describe", "object": object }))
            .await?;
        let mut node = json!({
            "nodeId": 0,
            "backendNodeId": self.node_id(of, &said["number"])?,
            "nodeName": said["name"],
        });
        if let Some(child) = said["child"].as_u64()
            && let Some(shown) = self.inside(of, child).await
        {
            node["frameId"] = shown.into();
        }
        Ok(json!({ "node": node }))
    }

    /// The frame at this place among those of another.
    async fn inside(&self, of: &str, child: u64) -> Option<String> {
        let frames = self.frames().await;
        let (_, path) = frames.iter().find(|(one, _)| one == of)?;
        let is = |one: &Vec<usize>| {
            { one.split_last() }.is_some_and(|(at, above)| {
                above == path && u64::try_from(*at).is_ok_and(|at| at == child)
            })
        };
        let (inner, _) = frames.iter().find(|(_, one)| is(one))?;
        Some(inner.clone())
    }

    /// The frame's place in the one that it is in, and that one.
    async fn above(&self, id: &str) -> Result<(String, usize), String> {
        let frames = self.frames().await;
        let path = { frames.iter() }.find(|(of, _)| of == id);
        let (at, above) = path
            .and_then(|(_, path)| path.split_last())
            .ok_or(NO_FRAME)?;
        let parent = frames.iter().find(|(_, path)| path == above);
        let (parent, _) = parent.ok_or(NO_FRAME)?;
        Ok((parent.clone(), *at))
    }

    async fn frame_owner(&self, id: &str) -> Answer {
        let (parent, child) = self.above(id).await?;
        let owner = self
            .ask(&parent, json!({ "do": "owner", "child": child }))
            .await?;
        let number = self.node_id(&parent, &owner["number"])?;
        Ok(json!({ "backendNodeId": number }))
    }

    /// Where the document stands in the page, through the frames that it is in.
    async fn in_the_page(&self, of: &str) -> Result<Stands, String> {
        let mut stands = Stands::default();
        if self.lock().main().is_some_and(|main| main.of == of) {
            return Ok(stands);
        }
        let mut at = of.to_owned();
        for _ in 0..MOST_FRAMES {
            let (parent, child) = self.above(&at).await?;
            let owner = self
                .ask(&parent, json!({ "do": "owner", "child": child }))
                .await?;
            let shown = self
                .ask(&parent, json!({ "do": "box", "number": owner["number"] }))
                .await?;
            let view = self.lock().doc(&at).map(|doc| doc.view);
            stands.goes_into(&shown, view.unwrap_or_default());
            if self.lock().main().is_some_and(|main| main.of == parent) {
                return Ok(stands);
            }
            at = parent;
        }
        refused(NO_FRAME).map(|_| stands)
    }

    // Scripts.

    async fn evaluate(&self, given: &Value) -> Answer {
        let (script, awaits) = (text(given, "expression"), given["awaitPromise"] == true);
        if let Some(context) = given.get("contextId") {
            let of = self.context(context)?;
            let order = json!({
                "do": "evaluate", "expression": script,
                "byValue": given["returnByValue"] == true, "awaits": awaits,
            });
            return self.ask(&of, order).await;
        }
        // An engine that shows such a file itself does so whatever a page says.
        if script == "navigator.pdfViewerEnabled" {
            return Ok(json!({ "result": { "type": "boolean", "value": true } }));
        }
        let main = self.main().await?;
        let body = self
            .ask(&main, json!({ "do": "prepare", "script": script }))
            .await?;
        // The page forbids nothing here: this is what the script itself got wrong.
        let Some(body) = body.as_str() else {
            return Ok(body);
        };
        let body = RUN
            .replace("__AWAITS__", if awaits { "true" } else { "false" })
            .replace("__BODY__", body);
        let said = self.engine(true, |number| Order::Run(number, body)).await?;
        serde_json::from_str(said.as_str().unwrap_or_default())
            .map_err(|_| "The page did not say what the script is worth".to_owned())
    }

    async fn call(&self, given: &Value) -> Answer {
        let object = given.get("objectId");
        let of = match object {
            Some(object) => owner(object)?.to_owned(),
            None => self.context(&given["executionContextId"])?,
        };
        let empty = Vec::new();
        let values = given["arguments"].as_array().unwrap_or(&empty);
        for value in values {
            if value
                .get("objectId")
                .is_some_and(|one| owner(one) != Ok(&of))
            {
                return refused("Argument should belong to the same JavaScript world");
            }
        }
        let order = json!({
            "do": "call", "code": given["functionDeclaration"], "object": object, "given": values,
            "byValue": given["returnByValue"] == true, "awaits": given["awaitPromise"] == true,
        });
        self.ask(&of, order).await
    }

    /// Asks the engine itself, by a number.
    async fn engine(&self, runs: bool, order: impl FnOnce(u64) -> Order) -> Answer {
        let (answer, answered) = oneshot::channel();
        let number = {
            let mut state = self.lock();
            let number = state.number();
            state.engine.insert(number, (runs, answer));
            number
        };
        let _forgotten = Forgotten(self, number);
        self.order(order(number));
        answered.await.unwrap_or_else(|_| refused(DESTROYED))
    }

    /// Whether the page's scripts take turns, as they do unless one holds on to it.
    async fn ping(&self) {
        if let Ok(main) = self.main().await {
            let _ = self.ask(&main, json!({ "do": "ping" })).await;
        }
    }

    async fn end_script(&self) {
        self.lock().end_scripts("Execution was terminated");
        self.end_if_stuck().await;
    }

    /// Ends the page's process if one of its scripts holds on to it, and says whether it did.
    /// [`Self::ended`] says what comes then.
    async fn end_if_stuck(&self) -> bool {
        {
            let mut state = self.lock();
            if !state.may_hang() || std::mem::replace(&mut state.ends, true) {
                return false;
            }
        }
        let _ends = Ends(self);
        if tokio::time::timeout(STUCK, self.ping()).await.is_ok() {
            return false;
        }
        {
            let mut state = self.lock();
            // It may have gone by itself meanwhile.
            if state.asks || !state.may_hang() {
                return false;
            }
            state.kills = true;
        }
        let mut changed = self.0.changed.subscribe();
        self.order(Order::Kill);
        let ended = changed.wait_for(|()| !self.lock().kills);
        // When it ends later, what is to come then comes all the same.
        tokio::time::timeout(COMES, ended).await.is_ok()
    }

    /// The page's process has ended. One that was stuck is the page the person looks at, so it comes
    /// back, or where it was on its way to, unless somebody sends it elsewhere.
    fn ended(&self) {
        let mut state = self.lock();
        let was_stuck = std::mem::take(&mut state.kills);
        state.asks = false;
        state.load.ended = state.load.begun;
        if was_stuck {
            state.load.replaced = state.load.begun;
        }
        state.load.left = 0;
        state.forget(|_| true);
        state.end_scripts("Target crashed");
        if was_stuck && state.leaves == 0 {
            let again = match state.load.is_on_its_way() {
                true => Order::Go(state.load.to.clone()),
                false => Order::Reload { is_hard: false },
            };
            state.orders.push_back(again);
        }
    }

    // Input.

    /// Until the page did what it was given, and what comes of that is on its way: the first answer
    /// comes after the page asked to go elsewhere, the second after it was let.
    async fn settled(&self) {
        self.ping().await;
        self.ping().await;
    }

    async fn input(&self, order: Order) -> Answer {
        let _turn = self.0.input.lock().await;
        self.order(order);
        self.settled().await;
        Ok(json!({}))
    }

    async fn point(&self, given: &Value) -> Answer {
        let press = match text(given, "type") {
            "mouseMoved" => Press::Move,
            "mousePressed" => Press::Down,
            "mouseReleased" => Press::Up,
            _ => return refused("There is no such event"),
        };
        let (Some(x), Some(y)) = (given["x"].as_f64(), given["y"].as_f64()) else {
            return refused("The pointer has no place");
        };
        if self.is_carrying(press) {
            return Ok(json!({}));
        }
        let small = |name: &str| given[name].as_u64().and_then(|one| u8::try_from(one).ok());
        let pointed = self.input(Order::Pointer(Pointer {
            press,
            x,
            y,
            button: match text(given, "button") {
                "middle" => 1,
                "right" => 2,
                _ => 0,
            },
            buttons: small("buttons").unwrap_or(0),
            clicks: small("clickCount").unwrap_or(0).into(),
            modifiers: small("modifiers").unwrap_or(0),
        }));
        let pointed = pointed.await;
        if press == Press::Up {
            self.ends_drag(x, y).await;
        }
        pointed
    }

    async fn insert(&self, words: &str) -> Answer {
        let _turn = self.0.input.lock().await;
        let mut of = self.main().await?;
        loop {
            let child = self.ask(&of, json!({ "do": "focused" })).await?;
            let Some(child) = child.as_u64() else { break };
            match self.inside(&of, child).await {
                Some(inner) => of = inner,
                None => return Ok(json!({})),
            }
        }
        self.ask(&of, json!({ "do": "insert", "text": words }))
            .await?;
        self.settled().await;
        Ok(json!({}))
    }

    // Loads.

    fn history(&self) -> Value {
        let state = self.lock();
        let load = &state.load;
        let mut entries = Vec::new();
        if load.back {
            entries.push(json!({ "id": 1, "url": "" }));
        }
        let current = entries.len();
        entries.push(json!({ "id": 2, "url": load.url }));
        if load.forward {
            entries.push(json!({ "id": 3, "url": "" }));
        }
        json!({ "currentIndex": current, "entries": entries })
    }

    /// Sends the page somewhere, and waits until it is on its way. One that is stuck goes nowhere:
    /// it is ended first.
    async fn goes(&self, mut order: Order) -> Option<u32> {
        let _leaves = Leaves::new(self);
        let mut changed = self.0.changed.subscribe();
        for _ in 0..3 {
            // What a page that is being ended was told to load would end with it.
            if self.lock().ends {
                let _ = changed.wait_for(|()| !self.lock().ends).await;
            }
            let (before, from) = {
                let state = self.lock();
                (state.load.begun, state.load.url.clone())
            };
            let sent = self.sends(order.clone(), before, &from);
            let stuck = self.end_if_stuck();
            tokio::pin!(sent, stuck);
            let (begun, is_ended) = tokio::select! {
                biased;
                begun = &mut sent => {
                    let lives = begun.is_some_and(|begun| {
                        let state = self.lock();
                        !state.kills && begun > state.load.ended
                    });
                    // A page that is being ended takes with it what it has begun.
                    (begun, !lives && stuck.await)
                }
                is_ended = &mut stuck => match is_ended {
                    true => (None, true),
                    false => (sent.await, false),
                },
            };
            let state = self.lock();
            let is_lost = begun.is_some_and(|begun| begun <= state.load.ended);
            if !is_ended && !is_lost {
                return begun;
            }
            if !matches!(order, Order::Back | Order::Forward) {
                continue;
            }
            // It got there before it ended: another step would be one too many.
            if state.load.came > before {
                order = Order::Reload { is_hard: false };
            } else if state.load.url != from {
                // A step within the page, or only the address of where it was to go, which the
                // engine has at once. It is the right one in both cases.
                order = Order::Go(state.load.url.clone());
            }
        }
        None
    }

    async fn sends(&self, order: Order, before: u32, from: &str) -> Option<u32> {
        let mut changed = self.0.changed.subscribe();
        // Within a page the engine says nothing when it is there already.
        let is_within = match &order {
            Order::Go(to) => is_within(from, to),
            _ => true,
        };
        self.order(order);
        let begins = async {
            loop {
                if changed.changed().await.is_err() {
                    return None;
                }
                let state = self.lock();
                if state.load.begun > before {
                    return Some(state.load.begun);
                }
                if is_within && state.load.url != from {
                    return None;
                }
            }
        };
        let limit = if is_within { BEGINS } else { COMES };
        tokio::time::timeout(limit, begins).await.ok().flatten()
    }

    async fn navigate(&self, url: &str) -> Answer {
        if !["http://", "https://"]
            .iter()
            .any(|web| url.starts_with(web))
            && url != "about:blank"
        {
            return refused("Cannot navigate to invalid URL");
        }
        let mut changed = self.0.changed.subscribe();
        let within = is_within(&self.url(), url);
        let Some(mut load) = self.goes(Order::Go(url.to_owned())).await else {
            return match within {
                true => Ok(json!({ "frameId": MAIN })),
                false => refused("The page did not begin to load"),
            };
        };
        let to = self.lock().load.to.clone();
        loop {
            {
                let state = self.lock();
                // It ended with the page's process, and was sent there again.
                if load <= state.load.ended && state.load.begun > load && state.load.to == to {
                    load = state.load.begun;
                }
                let mut answer = json!({ "frameId": MAIN, "loaderId": loader(load) });
                if state.load.came >= load {
                    return Ok(answer);
                }
                if state.load.lost >= load || state.load.begun > load {
                    let why = match state.load.lost {
                        lost if lost == load => state.load.why.as_str(),
                        _ => "ERR_ABORTED",
                    };
                    answer["errorText"] = format!("net::{why}").into();
                    answer["isDownload"] = (state.load.file == load).into();
                    return Ok(answer);
                }
            }
            if changed.changed().await.is_err() {
                return refused(DESTROYED);
            }
        }
    }

    // What the engine says.

    /// Takes what the engine says, in its order.
    pub fn hears(&self, heard: Heard) {
        match heard {
            Heard::Said(question, words) => self.said(question, &words),
            Heard::Ran(number, answer) => self.engine_did(number, answer.map(Value::from)),
            Heard::Pictured(number, picture) => {
                self.engine_did(number, picture.map(Value::from));
            }
            Heard::Filmed(number, filmed) => {
                self.engine_did(number, filmed.map(|()| json!({})));
            }
            Heard::Begun { begun, url } => self.begins(begun, &url),
            Heard::Came {
                begun,
                url,
                status,
                back,
                forward,
            } => {
                {
                    let mut state = self.lock();
                    (state.load.back, state.load.forward) = (back, forward);
                }
                self.came(begun, url, status);
            }
            Heard::At {
                begun,
                url,
                loading,
                back,
                forward,
            } => self.at(begun, url, loading, (back, forward)),
            Heard::Fetches(begun) => self.lock().load.file = begun,
            Heard::Failed { begun, description } => self.lost(begun, &description),
            Heard::Crashed => self.ended(),
            Heard::Asks {
                kind,
                message,
                default,
            } => {
                self.lock().asks = true;
                let asks = json!({
                    "url": self.url(), "type": kind, "message": message, "defaultPrompt": default,
                    "hasBrowserHandler": true,
                });
                self.says("Page.javascriptDialogOpening", &asks);
            }
            Heard::Asked => {
                self.lock().asks = false;
                let closed = json!({ "result": true, "userInput": "" });
                self.says("Page.javascriptDialogClosed", &closed);
            }
        }
        self.0.changed.send_replace(());
        (self.0.wake)();
    }

    fn engine_did(&self, number: u64, answer: Answer) {
        if let Some((_, asked)) = self.lock().engine.remove(&number) {
            let _ = asked.send(answer);
        }
    }

    fn said(&self, question: u64, words: &str) {
        let said: Value = serde_json::from_str(words).unwrap_or_default();
        let of = text(&said, "of");
        if said["waits"] == true {
            let mut state = self.lock();
            let none = Order::Reply(question, "[]".into());
            let Some(doc) = state.doc(of) else {
                state.orders.push_back(none);
                return;
            };
            if let Some(before) = doc.question.replace(question) {
                state.orders.push_back(Order::Reply(before, "[]".into()));
            }
            state.hand_over(of);
            return;
        }
        self.lock()
            .orders
            .push_back(Order::Reply(question, String::new()));
        if let Some(comes) = said.get("comes") {
            self.comes(of, comes);
            return;
        }
        let (is_main, context, load) = {
            let mut state = self.lock();
            let Some(doc) = state.doc(of) else { return };
            (doc.is_main(), doc.context, doc.load)
        };
        if let Some(number) = said["id"].as_u64() {
            let asked = self.lock().asked.remove(&number);
            if let Some((_, answer)) = asked.filter(|(whom, _)| whom == of) {
                let _ = answer.send(match said.get("lost") {
                    Some(why) => refused(why.as_str().unwrap_or_default()),
                    None => Ok(said["did"].clone()),
                });
            }
        } else if let Some(name) = said["bound"].as_str() {
            let called =
                json!({ "name": name, "payload": said["words"], "executionContextId": context });
            self.says("Runtime.bindingCalled", &called);
        } else if said["logs"].is_object() {
            let logs = &said["logs"];
            let words = json!([{ "type": "string", "value": logs["text"] }]);
            let logged = json!({
                "type": logs["level"], "args": words, "executionContextId": context, "timestamp": 0,
            });
            self.says("Runtime.consoleAPICalled", &logged);
        } else if said["loads"].is_object() {
            let loads = &said["loads"];
            let number = self.lock().number();
            let response = json!({ "url": loads["url"], "status": loads["status"] });
            let loaded = json!({ "requestId": format!("part-{number}"), "response": response });
            self.says("Network.responseReceived", &loaded);
        } else if let Some(input) = said["picks"].as_i64() {
            let frame = if is_main { MAIN } else { of };
            self.picks(frame, context * NODES + input % NODES);
        } else if said["drags"].is_object() {
            self.carries(of, &said["drags"]);
        } else if said["sized"] == true && is_main {
            self.says("Page.frameResized", &json!({}));
        } else if let Some(stage) = said["stage"].as_u64().filter(|_| is_main) {
            self.gets_to(load, stage);
        } else if said["goes"] == true {
            {
                let mut state = self.lock();
                state.forget(|doc| doc.of == of);
                if is_main {
                    state.load.left = load;
                }
            }
            if !is_main {
                let gone = json!({ "frameId": of, "reason": "remove" });
                self.says("Page.frameDetached", &gone);
            }
        }
    }

    fn comes(&self, of: &str, comes: &Value) {
        let path: Option<Vec<usize>> = { comes["path"].as_array().into_iter().flatten() }
            .map(|at| usize::try_from(at.as_i64()?).ok())
            .collect();
        let Some(path) = path.filter(|_| !of.is_empty()) else {
            return;
        };
        let (is_main, url) = (path.is_empty(), text(comes, "url").to_owned());
        let load = {
            let mut state = self.lock();
            // A page brings its frames, and takes those of the one before along.
            state.forget(|doc| is_main || doc.of == of);
            if state.docs.len() >= MOST_FRAMES {
                return;
            }
            state.contexts += 1;
            let (context, load) = (state.contexts, state.load.came);
            state.docs.push(Doc {
                of: of.to_owned(),
                context,
                path,
                view: (0.0, 0.0),
                url: url.clone(),
                load,
                question: None,
                orders: Vec::new(),
            });
            load
        };
        if !is_main {
            let frame = json!({ "id": of, "parentId": MAIN, "loaderId": of, "url": url });
            self.says("Page.frameNavigated", &json!({ "frame": frame }));
        } else if let Some(stage) = comes["stage"].as_u64() {
            self.gets_to(load, stage);
        }
    }

    /// How far the document of the page is.
    fn gets_to(&self, load: u32, stage: u64) {
        {
            let mut state = self.lock();
            if load == 0 || load != state.load.came || state.load.done >= load || stage == 0 {
                return;
            }
            if stage == 2 {
                state.load.done = load;
            }
        }
        (self.0.to_server)(load_event(load, "DOMContentLoaded"));
        if stage == 2 {
            (self.0.to_server)(load_event(load, "load"));
            self.says("Page.loadEventFired", &json!({ "timestamp": 0 }));
            self.says("Page.frameStoppedLoading", &json!({ "frameId": MAIN }));
        }
    }

    fn begins(&self, load: u32, url: &str) {
        let before = {
            let mut state = self.lock();
            if load <= state.load.begun {
                return;
            }
            url.clone_into(&mut state.load.to);
            std::mem::replace(&mut state.load.begun, load)
        };
        self.ends_without_page(before);
        let goes = json!({
            "frameId": MAIN, "reason": "other", "url": url, "disposition": "currentTab",
        });
        self.says("Page.frameRequestedNavigation", &goes);
        let request = json!({
            "requestId": loader(load), "loaderId": loader(load), "frameId": MAIN,
            "type": "Document", "request": { "url": url, "method": "GET" },
        });
        self.says("Network.requestWillBeSent", &request);
    }

    /// One that neither came nor failed until now does not come any more: it was stopped, another
    /// took its place, or it is a file.
    fn ends_without_page(&self, load: u32) {
        {
            let state = self.lock();
            if load == 0 || state.load.came >= load || state.load.lost >= load {
                return;
            }
        }
        self.lost(load, "ERR_ABORTED");
    }

    fn came(&self, load: u32, url: String, status: Option<u16>) {
        {
            let mut state = self.lock();
            if load <= state.load.came {
                return;
            }
            state.load.came = load;
            state.asks = false;
            state.load.url.clone_from(&url);
            state.forget(|_| true);
            state.end_scripts("Inspected target navigated or closed");
        }
        let id = loader(load);
        let response = json!({
            "requestId": id, "loaderId": id, "frameId": MAIN, "type": "Document",
            "response": { "url": url, "status": status },
        });
        self.says("Network.responseReceived", &response);
        self.says("Network.loadingFinished", &json!({ "requestId": id }));
        let frame = json!({ "id": MAIN, "loaderId": id, "url": url });
        self.says("Page.frameNavigated", &json!({ "frame": frame }));
    }

    fn lost(&self, load: u32, why: &str) {
        {
            let mut state = self.lock();
            if load
                <= state
                    .load
                    .lost
                    .max(state.load.came)
                    .max(state.load.replaced)
            {
                return;
            }
            state.load.lost = load;
            why.clone_into(&mut state.load.why);
        }
        let failed = json!({
            "requestId": loader(load), "type": "Document", "errorText": format!("net::{why}"),
            "canceled": why == "ERR_ABORTED",
        });
        self.says("Network.loadingFailed", &failed);
        self.says("Page.frameStoppedLoading", &json!({ "frameId": MAIN }));
        if why != "ERR_ABORTED" {
            // The app draws over the page what Chromium has a page for.
            let frame = json!({
                "id": MAIN, "loaderId": loader(load), "url": FAILED,
            });
            self.says("Page.frameNavigated", &json!({ "frame": frame }));
            (self.0.to_server)(load_event(load, "load"));
        }
    }

    fn at(&self, begun: u32, url: String, loading: bool, (back, forward): (bool, bool)) {
        let (came, moved) = {
            let mut state = self.lock();
            let load = &mut state.load;
            if begun != load.begun || begun > 0 && begun <= load.replaced {
                return;
            }
            (load.back, load.forward) = (back, forward);
            let is_there = load.came == begun && begun > 0;
            // None is what an engine says whose process has just ended.
            let moved = is_there && load.url != url && !url.is_empty();
            if moved {
                load.url.clone_from(&url);
            }
            (is_there, moved)
        };
        if moved {
            let within = json!({ "frameId": MAIN, "url": url });
            self.says("Page.navigatedWithinDocument", &within);
        }
        if !loading {
            self.ends_without_page(begun);
            if came {
                // Also of what has no script, such as a picture.
                self.gets_to(begun, 2);
            }
        }
    }
}

/// The document that has this object.
fn owner(object: &Value) -> Result<&str, String> {
    let of = object.as_str().and_then(|object| object.split_once(':'));
    of.map(|(of, _)| of)
        .ok_or_else(|| "Could not find object with given id".to_owned())
}

/// Takes back what was asked when nobody waits for it any more.
struct Forgotten<'a>(&'a Driver, u64);

impl Drop for Forgotten<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.asked.remove(&self.1);
        state.engine.remove(&self.1);
    }
}

/// How what is told from a document's own corner is told from the page's.
#[derive(Clone, Copy, Debug)]
struct Stands {
    left: f64,
    top: f64,
    across: f64,
    down: f64,
}

impl Default for Stands {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            across: 1.0,
            down: 1.0,
        }
    }
}

impl Stands {
    /// `shown` is what the frame above has it in, a quad, and `view` its own size.
    fn goes_into(&mut self, shown: &Value, (width, height): (f64, f64)) {
        let at = |at: usize| shown[at].as_f64().unwrap_or_default();
        let by = |shown: f64, own: f64| {
            // Bars at its side are no reason to scale it.
            let by = shown / own;
            if own > 0.0 && (by - 1.0).abs() > 0.03 {
                by
            } else {
                1.0
            }
        };
        let (across, down) = (by(at(2) - at(0), width), by(at(5) - at(1), height));
        self.left = at(0) + self.left * across;
        self.top = at(1) + self.top * down;
        self.across *= across;
        self.down *= down;
    }

    fn quad(self, quad: &Value) -> Vec<f64> {
        let sides = quad.as_array().into_iter().flatten().enumerate();
        sides
            .map(|(at, side)| {
                let side = side.as_f64().unwrap_or_default();
                match at % 2 {
                    0 => self.left + side * self.across,
                    _ => self.top + side * self.down,
                }
            })
            .collect()
    }
}
