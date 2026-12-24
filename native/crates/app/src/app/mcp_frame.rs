//! An app of an MCP server in the answer (the web app's `McpAppFrame`): its document runs on the
//! server as a shown page does, what it posts comes over the page's socket, and this decides what
//! is done with it. A call of a tool that changes something, a message and a file to save wait for
//! the person, under the app.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use rune::KeyEvent;
use serde_json::{Value, json};
use talia_native_client::browser::stream::Watch;
use talia_native_client::client::Call;
use talia_native_client::mcp_frame::{self, Ask, Download, Host, Out, Refusal, Shown};
use talia_native_client::send::Outgoing;
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, html, secret};

use super::browser::{Pressed, page_key, painter};
use super::html::{Place, Size, Spot};
use super::live_html::{Live, MOST};
use super::notices::Notice;
use super::{Main, Millis};

const MOST_SAVED: usize = 25 * 1024 * 1024;
/// How many files one "Allow" saves; for more the person is asked again. Together they are no
/// larger than [`MOST_SAVED`].
pub const MOST_FILES: usize = 5;
/// The longest text an app writes to the clipboard.
const MOST_COPIED: usize = 200_000;
/// The box of a question's arguments or message is so high before all of it is asked for.
const LINES: usize = 7;
const COLUMNS: usize = 30;
/// A new question does not take a press for this long: it stands where the one before stood.
pub const SETTLE: Millis = 600;

/// What waits for the person.
pub struct Question {
    pub token: u32,
    pub words: String,
    /// The arguments of a call, or the message.
    pub detail: String,
    /// Since when it is on screen where it is now.
    pub since: Option<Millis>,
    /// Where that is.
    at: Option<[i32; 4]>,
    /// The person asked for all of a detail that was cut.
    pub all: bool,
    then: Allowed,
}

impl Question {
    /// Not all of the detail shows yet, and until it does it cannot be allowed.
    #[must_use]
    pub fn cut(&self) -> bool {
        let lines = self.detail.lines();
        let shown: usize = lines
            .map(|line| line.chars().count().div_ceil(COLUMNS).max(1))
            .sum();
        !self.all && shown > LINES
    }
}

enum Allowed {
    Call { name: String, arguments: Value },
    Send { text: String },
    Save(Vec<Download>),
}

/// The host's side of one running app.
pub struct Run {
    pub(super) host: Host,
    pub app: Shown,
    /// The thread its pane showed when it was run: with another one it is closed.
    thread: Option<String>,
    pub questions: VecDeque<Question>,
    tool: Option<Value>,
    /// A height the app said while a question waited: taken when none does.
    wanted: Option<f64>,
}

impl Run {
    /// Something the app asked for is not done with.
    #[must_use]
    pub fn busy(&self) -> bool {
        !self.questions.is_empty() || self.host.busy()
    }
}

/// What is kept of an app that is shown, run or not.
#[derive(Clone, Default)]
pub struct View {
    pub size: Option<Size>,
    /// The theme under the protocol's names.
    variables: Value,
    /// What the app last said its height is.
    pub height: Option<u32>,
    /// It asked to be closed.
    pub closed: bool,
    visible: bool,
    /// Its element is in the window.
    mounted: bool,
}

/// The app that fills the window.
struct Full {
    number: u64,
    /// The side chat of an app that was shown beside the thread.
    side: Option<String>,
    /// What its pane showed: the app does not stay over another thread.
    thread: Option<String>,
}

#[derive(Default)]
pub struct State {
    views: HashMap<(Spot, String), View>,
    /// Messages of apps on their way, with the app and its request.
    sends: Vec<(String, Outgoing, u64, u32)>,
    full: Option<Full>,
    /// How often an app has stopped filling the window.
    pub left: u32,
}

impl State {
    /// A running page is closed.
    pub(super) fn closed(&mut self, number: u64) {
        if self.is_full(number) {
            self.full = None;
        }
    }

    /// Whether this app fills the window.
    #[must_use]
    pub fn is_full(&self, number: u64) -> bool {
        self.full.as_ref().is_some_and(|full| full.number == number)
    }

    #[must_use]
    pub fn view(&self, spot: Spot, attachment: &str) -> Option<&View> {
        self.views.get(&(spot, attachment.to_owned()))
    }
}

fn key(spot: Spot, app: &Shown) -> (Spot, String) {
    (spot, app.app.attachment.clone())
}

pub(crate) fn page(app: &Shown, height: u32) -> html::Page {
    html::Page {
        attachment: app.app.attachment.clone(),
        title: app.app.server.clone(),
        height,
        heights: Vec::new(),
        thread: app.thread.clone(),
    }
}

/// `McpAppHostContext`.
fn context(view: &View, tool: Option<&Value>, full: Option<(u32, u32)>) -> Value {
    let size = view.size;
    let (time_zone, locale) = talia_native_client::time::system_place();
    let mut context = json!({
        "theme": if size.is_some_and(|size| !size.dark) { "light" } else { "dark" },
        "styles": { "variables": view.variables },
        "displayMode": if full.is_some() { "fullscreen" } else { "inline" },
        "availableDisplayModes": ["inline", "fullscreen"],
        "containerDimensions": full.map_or_else(
            || json!({
                "width": size.map_or(0, |size| size.width),
                "maxHeight": mcp_frame::HEIGHTS.1,
            }),
            |(width, height)| json!({ "width": width, "height": height }),
        ),
        "platform": "desktop",
        "locale": locale,
        "timeZone": time_zone,
        "userAgent": format!("t3-code/{}", env!("CARGO_PKG_VERSION")),
        "deviceCapabilities": { "touch": false, "hover": true },
        "safeAreaInsets": { "top": 0, "right": 0, "bottom": 0, "left": 0 },
    });
    if let Some(tool) = tool {
        context["toolInfo"] = json!({ "tool": tool });
    }
    context
}

impl Main {
    /// The app's element was laid out, `size.width` wide.
    pub fn app_laid_out(&mut self, spot: Spot, app: &Shown, size: Size, variables: Value) {
        let mut views = std::mem::take(&mut self.mcp_frame.views);
        // What was kept for a pane that is gone.
        views.retain(|(spot, _), _| self.pane_ref(spot.pane).is_some());
        self.mcp_frame.views = views;
        // A row of the next thread may have the same file: the app of the last one is not its.
        self.close_left_apps();
        let view = self.mcp_frame.views.entry(key(spot, app)).or_default();
        view.mounted = true;
        if view.size == Some(size) && view.variables == variables {
            return;
        }
        let first = view.size.is_none();
        view.size = Some(size);
        view.variables = variables;
        let visible = view.visible;
        self.html.version += 1;
        if first {
            if visible {
                self.run_app(spot, app, false);
            }
            return;
        }
        self.app_changed(spot, &app.app.attachment);
    }

    /// The app came on screen or left it.
    pub fn app_seen(&mut self, spot: Spot, app: &Shown, on: bool) {
        self.mcp_frame
            .views
            .entry(key(spot, app))
            .or_default()
            .visible = on;
        if on {
            self.run_app(spot, app, false);
        }
    }

    /// The app's element is no more.
    pub fn app_gone(&mut self, spot: Spot, attachment: &str) {
        if let Some(view) = self.mcp_frame.views.get_mut(&(spot, attachment.to_owned())) {
            view.visible = false;
            view.mounted = false;
        }
        if let Some(number) = self.html.live.get(spot, attachment).map(|live| live.number) {
            // Full screen, the app outlasts the row that scrolled out from under it.
            if self.full_app() != Some(number) {
                self.close_live(number);
            }
        }
        self.left_page(spot, attachment);
    }

    /// Starts an app. `by_hand` when the person asked for it: then one that was closed comes back,
    /// and the page looked at longest ago makes room.
    pub fn run_app(&mut self, spot: Spot, app: &Shown, by_hand: bool) {
        let attachment = app.app.attachment.as_str();
        if self.html.live.get(spot, attachment).is_some() {
            return;
        }
        let Some(view) = self.mcp_frame.views.get_mut(&key(spot, app)) else {
            return;
        };
        if by_hand {
            view.closed = false;
        }
        let Some(size) = view.size.filter(|_| !view.closed) else {
            return;
        };
        let height = view.height.unwrap_or(mcp_frame::DEFAULT_HEIGHT);
        if by_hand {
            self.left_page(spot, attachment);
        } else if self.html.live.all().len() >= MOST
            || self.html.live.refused(spot, attachment).is_some()
        {
            return;
        }
        if !self.room_for_live() {
            if by_hand {
                self.say_no_room("The app was not run");
            }
            return;
        }
        let number = self.watch_number();
        let page = page(app, height);
        let path = html::live_path(
            &page,
            (size.width, height),
            size.scale,
            size.dark,
            size.background,
        ) + if app.app.copies {
            "&app=1&copy=1"
        } else {
            "&app=1"
        };
        let run = Run {
            host: Host::new(&app.app, env!("CARGO_PKG_VERSION")),
            app: app.clone(),
            thread: self
                .pane_ref(spot.pane)
                .and_then(|pane| pane.thread())
                .map(str::to_owned),
            questions: VecDeque::new(),
            tool: None,
            wanted: None,
        };
        let live = Live::new(spot, page, size, height, number, Some(Box::new(run)));
        let watch = Watch {
            path,
            paint: painter(live.picture.clone()),
        };
        self.html.live.push(live);
        self.html.version += 1;
        self.act(Action::Watch { number, watch });
        self.ask_app_call(number, app);
    }

    /// The tool call the app belongs to and the definition of its tool.
    fn ask_app_call(&mut self, number: u64, app: &Shown) {
        let payload = json!({ "threadId": app.thread, "itemId": app.item });
        let call = Call::read("orchestration.getTurnItem", payload);
        self.call(call, move |main, answer| {
            let Ok(answer) = answer else {
                return;
            };
            let item = &answer["item"];
            let arguments = item["input"].clone();
            let result = item["output"].get("result").cloned();
            main.app_host(number, |host, _| host.set_tool_call(arguments, result));
        });
        let payload = json!({ "threadId": app.thread, "itemId": app.item, "name": app.app.tool });
        let call = Call::read("mcpApps.toolInfo", payload);
        self.call(call, move |main, answer| {
            // Without it the app is only not told what its tool is.
            let Some(tool) = answer.ok().and_then(|info| info.get("tool").cloned()) else {
                return;
            };
            if let Some(run) = main.app_run(number) {
                run.tool = Some(tool);
            }
            main.app_context(number);
        });
    }

    fn app_run(&mut self, number: u64) -> Option<&mut Run> {
        self.html.live.number(number)?.app.as_deref_mut()
    }

    /// Has the host of a running app do something, and does what comes of it. Nothing for an app
    /// that was closed meanwhile.
    fn app_host(&mut self, number: u64, run: impl FnOnce(&mut Host, Value) -> Vec<Out>) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let spot = live.spot;
        let size = (live.size.width, live.height);
        let full = self.mcp_frame.is_full(number).then_some(size);
        let Some(running) = live.app.as_deref_mut() else {
            return;
        };
        let Some(view) = self.mcp_frame.views.get(&key(spot, &running.app)) else {
            return;
        };
        let context = context(view, running.tool.as_ref(), full);
        let out = run(&mut running.host, context);
        self.perform(number, out);
    }

    fn app_context(&mut self, number: u64) {
        self.app_host(number, |host, context| host.context_changed(&context));
    }

    /// The width or the theme changed: the page gets the size, the app is told.
    fn app_changed(&mut self, spot: Spot, attachment: &str) {
        let Some(view) = self.mcp_frame.views.get(&(spot, attachment.to_owned())) else {
            return;
        };
        let Some(size) = view.size else {
            return;
        };
        let Some(number) = self.html.live.get(spot, attachment).map(|live| live.number) else {
            return;
        };
        // Full screen, the row's width is for later.
        if !self.mcp_frame.is_full(number) {
            self.resize_app(number, size.width, None);
        }
        self.app_context(number);
    }

    /// The app that fills the window, while its pane shows the same thread and, for one in a
    /// side chat, the same side chat.
    #[must_use]
    pub fn full_app(&self) -> Option<u64> {
        let full = self.mcp_frame.full.as_ref()?;
        let live = self
            .html
            .live
            .all()
            .iter()
            .find(|one| one.number == full.number)?;
        let shows = self.pane_ref(live.spot.pane)?.thread().map(str::to_owned);
        let side = live.spot.place != Place::Side || self.side_of(live.spot) == full.side;
        (shows == full.thread && side).then_some(full.number)
    }

    /// The side chat that is shown in an app's pane.
    fn side_of(&self, spot: Spot) -> Option<String> {
        let shown = self.with_pane(spot.pane, |main| main.side_shown().map(str::to_owned));
        shown.flatten()
    }

    /// Closes the apps of a side chat that their pane no longer shows: another side chat's row of
    /// the same file is not theirs, and what they send would go to the one that is gone.
    pub(crate) fn close_side_apps(&mut self) {
        let other = |one: &&Live| {
            let of = one.app.as_ref().and_then(|run| run.app.side.as_deref());
            let side = one.spot.place == Place::Side && of.is_some();
            side && self.side_of(one.spot).as_deref() != of
        };
        let gone = self.html.live.all().iter().filter(other);
        let gone: Vec<u64> = gone.map(|one| one.number).collect();
        for number in gone {
            self.close_live(number);
        }
    }

    /// Whether the app that fills the window can use a key that is also a shortcut.
    #[must_use]
    pub fn full_takes(&self, event: &KeyEvent) -> bool {
        !matches!(page_key(true, event), Err(Pressed::No))
    }

    /// Something in the app's thread waits for the person.
    fn app_awaits_person(&self, spot: Spot, side: Option<&str>) -> bool {
        let waits = |kind: &Kind| match kind {
            Kind::Approval(one) => one.waiting.pending,
            Kind::Secret(one) => one.state == secret::State::Pending && !one.elsewhere,
            _ => false,
        };
        // The list knows of what no row of the thread says, as of a secret asked for.
        let raised = |main: &Main, thread: &str| {
            let row = main.view.shell.thread(thread);
            row.is_some_and(|row| {
                matches!(
                    row.shown_state(),
                    ThreadState::NeedsApproval | ThreadState::NeedsInput
                )
            })
        };
        let pane = self.with_pane(spot.pane, |main| {
            let mut items = main.thread().into_iter().flat_map(|thread| &*thread.items);
            main.approvals().next().is_some()
                || main.question().is_some()
                || items.any(|item| waits(&item.kind))
                || main.thread_id().is_some_and(|thread| raised(main, thread))
        });
        pane == Some(true)
            || side.is_some_and(|side| {
                self.side_asked(side).is_some()
                    || self.side_items(side).any(waits)
                    || raised(self, side)
            })
    }

    /// Full screen, if nothing speaks against it: nothing waits for the person, no app's
    /// question is open, and no other app is there.
    fn app_fill(&mut self, number: u64) -> bool {
        if self.mcp_frame.is_full(number) {
            return true;
        }
        let Some(live) = self.html.live.number(number) else {
            return false;
        };
        let spot = live.spot;
        let Some(run) = live.app.as_deref() else {
            return false;
        };
        let side = run.app.side.clone();
        let mut apps = self
            .html
            .live
            .all()
            .iter()
            .filter_map(|one| one.app.as_deref());
        // A question under any app: it would lie there unseen, and be ready under the pointer.
        let asked = apps.any(|run| !run.questions.is_empty());
        if self.beside.behind
            || asked
            || self.full_app().is_some()
            || self.app_awaits_person(spot, side.as_deref())
        {
            return false;
        }
        let shows = self.pane_ref(spot.pane).and_then(|pane| pane.thread());
        self.mcp_frame.full = Some(Full {
            number,
            thread: shows.map(str::to_owned),
            side,
        });
        self.html.version += 1;
        true
    }

    /// Back into the answer.
    pub fn leave_full(&mut self) {
        self.end_full(None);
    }

    /// [`Main::leave_full`]. `asking` is the app that now has a question: it is not closed for
    /// its row being out of sight, or the question would be gone without a word.
    fn end_full(&mut self, asking: Option<u64>) {
        let Some(full) = self.mcp_frame.full.take() else {
            return;
        };
        self.html.version += 1;
        // A press made full screen is not one for the next.
        if let Some(live) = self.html.live.number(full.number) {
            live.armed = None;
        }
        // What waited underneath is seen only from now: its time starts when it is.
        self.mcp_frame.left += 1;
        let apps = self.html.live.all().iter().map(|one| one.number);
        for number in apps.collect::<Vec<_>>() {
            let questions = self.app_run(number).map(|run| &mut run.questions);
            for question in questions.into_iter().flatten() {
                question.since = None;
                question.at = None;
            }
        }
        let Some(live) = self.html.live.number(full.number) else {
            return;
        };
        let (spot, attachment) = (live.spot, live.page.attachment.clone());
        let attachment = (spot, attachment);
        let view = self.mcp_frame.views.get(&attachment);
        // Its row is out of sight: the app goes with it, but not with a question of its own.
        let asks = asking == Some(full.number);
        let server = live.app.as_ref().map(|run| run.app.app.server.clone());
        let Some(view) = view.filter(|view| view.mounted || asks) else {
            self.close_live(full.number);
            return;
        };
        if !view.mounted {
            let title = format!("The {} app asks something", server.unwrap_or_default());
            let words = "Scroll to it in the answer to allow or decline.";
            self.notify(Notice::info(title).text(words.to_owned()));
        }
        let view = self.mcp_frame.views.get(&attachment);
        let Some(view) = view else {
            return;
        };
        let height = view.height.unwrap_or(mcp_frame::DEFAULT_HEIGHT);
        if let Some(size) = view.size {
            self.resize_app(full.number, size.width, Some(height));
        }
        self.app_context(full.number);
    }

    /// The full screen was laid out, with so much room for the app.
    pub fn app_full_laid_out(&mut self, number: u64, width: u32, height: u32) {
        if !self.mcp_frame.is_full(number) {
            return;
        }
        let width = width.clamp(html::WIDTHS.0, html::WIDTHS.1);
        let height = height.clamp(mcp_frame::HEIGHTS.0, mcp_frame::HEIGHTS.1);
        self.resize_app(number, width, Some(height));
        self.app_context(number);
    }

    /// Closes the apps of a thread that their pane has left. A row that goes does that, but an
    /// app can outlast its row.
    fn close_left_apps(&mut self) {
        let left = |one: &&Live| {
            let shows = self.pane_ref(one.spot.pane).map(|pane| pane.thread());
            let ran = one.app.as_ref().map(|run| run.thread.as_deref());
            ran.is_some_and(|ran| shows != Some(ran))
        };
        let gone = self.html.live.all().iter().filter(left);
        let gone: Vec<u64> = gone.map(|one| one.number).collect();
        for number in gone {
            self.close_live(number);
        }
    }

    /// A question of the thread, a closed app or another thread in the pane ends full screen.
    pub(super) fn sync_full(&mut self) {
        self.close_left_apps();
        let Some(number) = self.mcp_frame.full.as_ref().map(|full| full.number) else {
            return;
        };
        let spot = self.html.live.number(number).map(|live| {
            let side = live.app.as_ref().and_then(|run| run.app.side.clone());
            (live.spot, side)
        });
        let stays = self.full_app().is_some()
            && spot.is_some_and(|(spot, side)| !self.app_awaits_person(spot, side.as_deref()));
        if !stays {
            self.leave_full();
        }
    }

    fn resize_app(&mut self, number: u64, width: u32, height: Option<u32>) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let height = height.unwrap_or(live.height);
        if (live.size.width, live.height) == (width, height) {
            return;
        }
        live.size.width = width;
        live.height = height;
        let connected = live.connected;
        self.html.version += 1;
        // Before the socket is open the size is told when it opens.
        if connected {
            self.tell_app(
                number,
                &json!({ "type": "size", "width": width, "height": height }),
            );
        }
    }

    pub(super) fn app_opened(&mut self, number: u64) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        if live.app.is_some() {
            let (width, height) = (live.size.width, live.height);
            self.tell_app(
                number,
                &json!({ "type": "size", "width": width, "height": height }),
            );
        }
    }

    fn tell_app(&mut self, number: u64, message: &Value) {
        self.act(Action::Tell {
            number,
            message: message.to_string().into(),
        });
    }

    /// What the app posted.
    pub(super) fn app_said(&mut self, number: u64, data: &Value) {
        if let Some(text) = data["talia/clipboard"].as_str() {
            // `execCommand` needs no declaration in the web, so none here.
            let command = data["talia/command"] == true;
            let copied = self.app_copies(number, text, command);
            if let Some(id) = data["talia/id"].as_u64() {
                let answer = json!({ "talia/copied": id, "ok": copied });
                self.tell_app(number, &json!({ "type": "app", "data": answer }));
            }
            return;
        }
        self.app_host(number, |host, context| host.receive(data, &context));
    }

    /// Text the app writes to the person's clipboard, just after a press in it: by the clipboard
    /// interface only if its server declared that, by the old copy command for any app. The app
    /// can say either itself, so only the press holds here. Whether it was taken.
    fn app_copies(&mut self, number: u64, text: &str, command: bool) -> bool {
        let may = command || self.app_run(number).is_some_and(|run| run.app.app.copies);
        let copies = may && text.len() <= MOST_COPIED && self.html.live.pressed(number);
        if copies {
            self.html.live.copy(text.to_owned());
        }
        copies
    }

    fn perform(&mut self, number: u64, out: Vec<Out>) {
        for out in out {
            match out {
                Out::Post(data) => self.tell_app(number, &json!({ "type": "app", "data": data })),
                Out::Height(height) => self.app_height(number, height),
                Out::Close => self.close_app(number),
                Out::Ask(token, ask) => self.app_asks(number, token, ask),
            }
        }
    }

    fn app_height(&mut self, number: u64, said: f64) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let (spot, width) = (live.spot, live.size.width);
        let full = self.mcp_frame.is_full(number);
        let Some(run) = live.app.as_deref_mut() else {
            return;
        };
        // Full screen has the height of the window.
        if full {
            return;
        }
        // What stands under the app must not move away from under the pointer.
        if !run.questions.is_empty() {
            run.wanted = Some(said);
            return;
        }
        let attachment = run.app.app.attachment.clone();
        let height = mcp_frame::height(said);
        if let Some(view) = self.mcp_frame.views.get_mut(&(spot, attachment)) {
            view.height = Some(height);
        }
        self.resize_app(number, width, Some(height));
    }

    /// Takes the height that waited, once no question does.
    fn app_release(&mut self, number: u64) {
        let Some(run) = self.app_run(number) else {
            return;
        };
        if run.questions.is_empty()
            && let Some(said) = run.wanted.take()
        {
            self.app_height(number, said);
        }
    }

    /// What an app asks when it wants to be closed. Full screen, it only goes back into the
    /// answer, as in the web app.
    fn close_app(&mut self, number: u64) {
        if self.mcp_frame.is_full(number) {
            self.leave_full();
            return;
        }
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let spot = live.spot;
        let attachment = live.page.attachment.clone();
        if let Some(view) = self.mcp_frame.views.get_mut(&(spot, attachment)) {
            view.closed = true;
        }
        self.close_live(number);
    }

    fn app_answer(&mut self, number: u64, token: u32, answer: Result<Value, Refusal>) {
        self.app_host(number, |host, _| host.answered(token, answer));
    }

    fn app_refuse(&mut self, number: u64, token: u32, why: &str) {
        self.app_answer(number, token, Err(Refusal::Host(why.to_owned())));
    }

    /// A call to the app's server, whose answer is the app's.
    fn app_call(&mut self, number: u64, token: u32, call: Call) {
        self.call(call, move |main, answer| {
            let answer = answer.map_err(|refusal| Refusal::Failed(words(&refusal)));
            main.app_answer(number, token, answer);
        });
    }

    fn ask_person(
        &mut self,
        number: u64,
        token: u32,
        words: String,
        detail: String,
        then: Allowed,
    ) {
        // A question stands under its app, in the answer: no app fills the window over it.
        self.end_full(Some(number));
        let Some(run) = self.app_run(number) else {
            return;
        };
        run.questions.push_back(Question {
            token,
            words,
            detail,
            since: None,
            at: None,
            all: false,
            then,
        });
        self.html.version += 1;
    }

    fn app_asks(&mut self, number: u64, token: u32, ask: Ask) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let spot = live.spot;
        // Only a press that was just made opens a link, and once.
        let Some(shown) = live.app.as_ref().map(|run| run.app.clone()) else {
            return;
        };
        let wants_press = matches!(ask, Ask::OpenLink { .. } | Ask::Fullscreen { on: true });
        let pressed = wants_press && self.html.live.pressed(number);
        let target = json!({ "threadId": shown.thread, "itemId": shown.item });
        let with = |key: &str, value: Value| {
            let mut payload = target.clone();
            payload[key] = value;
            payload
        };
        match ask {
            Ask::CallTool { name, arguments } => {
                let call = Call::read("mcpApps.toolInfo", with("name", json!(name)));
                self.call(call, move |main, answer| {
                    main.app_tool(number, token, &shown, name, arguments, answer);
                });
            }
            Ask::ReadResource { uri } => {
                let call = Call::read("mcpApps.readResource", with("uri", json!(uri)));
                self.app_call(number, token, call);
            }
            Ask::OpenLink { url } => {
                if !pressed {
                    self.app_refuse(number, token, "Links open only from a click in the app.");
                    return;
                }
                self.html.live.open_link(spot, url);
                self.app_answer(number, token, Ok(Value::Null));
            }
            Ask::UpdateContext {
                content,
                structured,
            } => {
                // A side chat's row may be its parent's: the note goes to the side chat.
                let conversation = if spot.place == Place::Side {
                    shown.side.clone()
                } else {
                    self.with_pane(spot.pane, |main| main.thread_id().map(str::to_owned))
                        .flatten()
                };
                let Some(conversation) = conversation else {
                    self.app_refuse(number, token, "Context notes are not available here.");
                    return;
                };
                let mut payload = with("conversationThreadId", json!(conversation));
                if let Some(content) = content {
                    payload["content"] = content;
                }
                if let Some(structured) = structured {
                    payload["structuredContent"] = structured;
                }
                let call = Call::change("mcpApps.updateModelContext", payload);
                self.app_call(number, token, call);
            }
            Ask::SendMessage { text } => {
                let words = format!("Send this message from {}?", shown.app.server);
                let then = Allowed::Send { text: text.clone() };
                self.ask_person(number, token, words, text, then);
            }
            Ask::Download(files) => self.ask_save(number, token, &shown.app.server, files),
            Ask::Fullscreen { on } => {
                // Only a press that was just made in the app fills the window.
                let full = on && pressed && self.app_fill(number);
                if !on && self.mcp_frame.is_full(number) {
                    self.leave_full();
                }
                let mode = if full { "fullscreen" } else { "inline" };
                self.app_answer(number, token, Ok(json!(mode)));
                self.app_context(number);
            }
        }
    }

    fn ask_save(&mut self, number: u64, token: u32, server: &str, files: Vec<Download>) {
        let names: Vec<&str> = files.iter().take(MOST_FILES).map(Download::name).collect();
        let mut words = format!("Save {} from {server}?", names.join(", "));
        if files.len() > MOST_FILES {
            let rest = files.len() - MOST_FILES;
            words.push_str(&format!(" ({rest} more are asked for after these.)"));
        }
        self.ask_person(number, token, words, String::new(), Allowed::Save(files));
    }

    /// What the app's server says of the tool an app wants to run.
    fn app_tool(
        &mut self,
        number: u64,
        token: u32,
        shown: &Shown,
        name: String,
        arguments: Value,
        answer: Result<Value, talia_native_client::Refusal>,
    ) {
        // Closed while the server was asked: nothing is run for it.
        if self.app_run(number).is_none() {
            return;
        }
        let info = match answer {
            Ok(info) => info,
            Err(refusal) => {
                self.app_answer(number, token, Err(Refusal::Failed(words(&refusal))));
                return;
            }
        };
        if info["callable"] != true {
            self.app_refuse(number, token, "This app cannot call that tool.");
            return;
        }
        if info["readOnly"] == true {
            self.app_run_tool(number, token, shown, &name, arguments);
            return;
        }
        let title = info["title"].as_str().unwrap_or(&name);
        let words = format!("Allow {} to run {title}?", shown.app.server);
        let detail = serde_json::to_string_pretty(&arguments).unwrap_or_default();
        self.ask_person(
            number,
            token,
            words,
            detail,
            Allowed::Call { name, arguments },
        );
    }

    fn app_run_tool(
        &mut self,
        number: u64,
        token: u32,
        shown: &Shown,
        name: &str,
        arguments: Value,
    ) {
        let payload = json!({
            "threadId": shown.thread, "itemId": shown.item, "name": name, "arguments": arguments,
        });
        let call = Call::change("mcpApps.callTool", payload);
        self.app_call(number, token, call);
    }

    /// The question under an app was laid out.
    pub fn app_question_shown(&mut self, number: u64, token: u32, rect: [f32; 4], now: Millis) {
        #[expect(clippy::cast_possible_truncation, reason = "points of a window")]
        let at = rect.map(|side| side.round() as i32);
        if let Some(run) = self.app_run(number)
            && let Some(first) = run.questions.front_mut()
            && first.token == token
            && first.at != Some(at)
        {
            first.at = Some(at);
            first.since = Some(now);
        }
    }

    /// The person wants all of what a question was cut off from.
    pub fn app_question_all(&mut self, number: u64, token: u32, now: Millis) {
        if let Some(run) = self.app_run(number)
            && let Some(first) = run.questions.front_mut()
            && first.token == token
        {
            first.all = true;
            first.since = Some(now);
            self.html.version += 1;
        }
    }

    /// The person answered the question under an app. `folder` is where files are saved.
    pub fn app_decide(
        &mut self,
        (number, token): (u64, u32),
        allow: bool,
        folder: Option<PathBuf>,
        now: Millis,
    ) {
        let Some(run) = self.app_run(number) else {
            return;
        };
        // A press that comes too early starts the wait again.
        if let Some(first) = run.questions.front_mut()
            && first.token == token
            && first.since.is_some_and(|since| now < since + SETTLE)
        {
            first.since = Some(now);
            return;
        }
        let first = run.questions.front();
        let settled = |one: &Question| one.since.is_some_and(|since| now >= since + SETTLE);
        let answers = |one: &Question| one.token == token && settled(one);
        if !first.is_some_and(|one| answers(one) && !(allow && one.cut())) {
            return;
        }
        let Some(question) = run.questions.pop_front() else {
            return;
        };
        let shown = run.app.clone();
        self.html.version += 1;
        self.app_release(number);
        if !allow {
            self.app_refuse(number, token, "Declined by the user.");
            return;
        }
        match question.then {
            Allowed::Call { name, arguments } => {
                self.app_run_tool(number, token, &shown, &name, arguments);
            }
            Allowed::Send { text } => self.app_send(number, token, text),
            Allowed::Save(files) => match folder {
                Some(folder) => self.app_save(number, token, folder, files.into(), (0, 0)),
                None => self.app_refuse(number, token, "Files cannot be saved here."),
            },
        }
    }

    /// The app's words as a message of the person in the thread or side chat it is shown in.
    fn app_send(&mut self, number: u64, token: u32, text: String) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let spot = live.spot;
        let side = live.app.as_ref().and_then(|run| run.app.side.clone());
        let sent = self.in_pane(spot.pane, |main| {
            // The pane's thread is not the one a side chat in it is of.
            let thread = if spot.place == Place::Side {
                side.filter(|side| !main.side_deleting(side))?
            } else {
                if main.handoff_closes_composer() || main.new_draft().is_some() {
                    return None;
                }
                main.thread_id().map(str::to_owned)?
            };
            let row = main.view.shell.thread(&thread).cloned();
            // Queued, and with no records attached, whatever the words say.
            let message = Outgoing {
                id: String::new(),
                context: None,
                leave_plan: row.is_some_and(|row| row.plan_mode),
                queue: true,
                text,
                pictures: Vec::new(),
                files: Vec::new(),
                model: None,
                access: None,
                compact_first: false,
                fresh: false,
            };
            // Not counted among the person's own: what fails does not go into their draft.
            main.message_sent_off(&thread);
            main.act(Action::Send {
                thread: thread.clone(),
                message: message.clone(),
            });
            Some((thread, message))
        });
        match sent.flatten() {
            Some((thread, message)) => {
                let sends = &mut self.mcp_frame.sends;
                sends.push((thread, message, number, token));
            }
            None => self.app_refuse(number, token, "Messages are not available here."),
        }
    }

    /// Messages on their way are still the apps' after pairing again, though the apps are gone:
    /// one that fails does not go into the person's draft.
    pub(super) fn take_over_app_sends(&mut self, old: &mut State) {
        let sends = std::mem::take(&mut old.sends).into_iter();
        // No app has the number 0: none of this window's is answered for another's message.
        let gone = sends.map(|(thread, message, _, token)| (thread, message, 0, token));
        self.mcp_frame.sends.extend(gone);
    }

    /// The end of a message an app had sent: the app is told. False for a message of the person.
    pub(super) fn app_message_ended(
        &mut self,
        thread: &str,
        message: &Outgoing,
        sent: Result<i64, (&str, bool)>,
    ) -> bool {
        let mut sends = self.mcp_frame.sends.iter();
        let of_it = |(at, one, ..): &(String, Outgoing, u64, u32)| at == thread && one == message;
        let Some(at) = sends.position(of_it) else {
            return false;
        };
        let (_, _, number, token) = self.mcp_frame.sends.remove(at);
        self.message_answered(thread, sent.ok());
        match sent {
            Ok(_) => self.app_answer(number, token, Ok(Value::Null)),
            Err((reason, maybe_arrived)) => {
                let (title, said) = if maybe_arrived {
                    let title = "The app's message may not have been sent";
                    (title, format!("{reason} It may have arrived."))
                } else {
                    ("The app's message was not sent", reason.to_owned())
                };
                self.notify(Notice::error(title).text(said.clone()));
                self.app_answer(number, token, Err(Refusal::Failed(said)));
            }
        }
        true
    }

    fn app_save(
        &mut self,
        number: u64,
        token: u32,
        folder: PathBuf,
        mut files: VecDeque<Download>,
        (count, total): (usize, usize),
    ) {
        // An app that was closed saves no more.
        let Some(run) = self.app_run(number) else {
            return;
        };
        let shown = run.app.clone();
        if count >= MOST_FILES && !files.is_empty() {
            self.ask_save(number, token, &shown.app.server, files.into());
            return;
        }
        let Some(file) = files.pop_front() else {
            self.app_answer(number, token, Ok(Value::Null));
            return;
        };
        match file {
            Download::Bytes { name, mime, bytes } => {
                let size = bytes.len();
                if size > MOST_SAVED {
                    self.app_refuse(number, token, &format!("{name} is too large to save."));
                    return;
                }
                if count > 0 && total + size > MOST_SAVED {
                    files.push_front(Download::Bytes { name, mime, bytes });
                    self.ask_save(number, token, &shown.app.server, files.into());
                    return;
                }
                let bytes: Arc<[u8]> = bytes.into();
                self.save_file(
                    folder.clone(),
                    name,
                    bytes,
                    move |main, saved| match saved {
                        Ok(path) => {
                            let notice = Notice::success("File downloaded");
                            main.notify(notice.text(path.as_str().unwrap_or_default()));
                            let saved = (count + 1, total + size);
                            main.app_save(number, token, folder, files, saved);
                        }
                        Err(refusal) => {
                            let said = words(&refusal);
                            main.notify(Notice::error("Download failed").text(said.clone()));
                            main.app_answer(number, token, Err(Refusal::Failed(said)));
                        }
                    },
                );
            }
            Download::Link { name, uri, mime } => {
                let payload = json!({ "threadId": shown.thread, "itemId": shown.item, "uri": uri });
                let call = Call::read("mcpApps.readResource", payload);
                self.call(call, move |main, answer| {
                    let read = match answer {
                        Ok(read) => read,
                        Err(refusal) => {
                            main.app_answer(number, token, Err(Refusal::Failed(words(&refusal))));
                            return;
                        }
                    };
                    let Some(bytes) = mcp_frame::resource_bytes(&read["contents"][0]) else {
                        main.app_refuse(number, token, &format!("{name} has no contents."));
                        return;
                    };
                    let mime = mime.unwrap_or_else(|| "application/octet-stream".to_owned());
                    files.push_front(Download::Bytes { name, mime, bytes });
                    main.app_save(number, token, folder, files, (count, total));
                });
            }
        }
    }
}

/// What a refusal of the server's says to an app and to the person.
fn words(refusal: &talia_native_client::Refusal) -> String {
    mcp_frame::server_words(&refusal.tag, &refusal.text)
}
