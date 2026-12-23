//! An app of an MCP server in the answer (the web app's `McpAppFrame`): its document runs on the
//! server as a shown page does, what it posts comes over the page's socket, and this decides what
//! is done with it. A call of a tool that changes something, a message and a file to save wait for
//! the person, under the app.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::browser::stream::Watch;
use talia_native_client::client::Call;
use talia_native_client::mcp_frame::{self, Ask, Download, Host, Out, Refusal, Shown};
use talia_native_client::send::Outgoing;
use talia_native_client::{Action, html};

use super::browser::painter;
use super::html::{Place, Size, Spot};
use super::live_html::{Live, MOST};
use super::notices::Notice;
use super::{Main, Millis};

const MOST_SAVED: usize = 25 * 1024 * 1024;
/// A new question does not take a press for this long: it stands where the one before stood.
pub const SETTLE: Millis = 600;

/// What waits for the person.
pub struct Question {
    pub token: u32,
    pub words: String,
    /// The arguments of a call, or the message.
    pub detail: String,
    /// When it was first on screen.
    pub since: Option<Millis>,
    then: Allowed,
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
    pub questions: VecDeque<Question>,
    tool: Option<Value>,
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
}

#[derive(Default)]
pub struct State {
    views: HashMap<(Spot, String), View>,
}

impl State {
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
fn context(view: &View, tool: Option<&Value>) -> Value {
    let size = view.size;
    let mut context = json!({
        "theme": if size.is_some_and(|size| !size.dark) { "light" } else { "dark" },
        "styles": { "variables": view.variables },
        "displayMode": "inline",
        "availableDisplayModes": ["inline"],
        "containerDimensions": {
            "width": size.map_or(0, |size| size.width),
            "maxHeight": mcp_frame::HEIGHTS.1,
        },
        "platform": "desktop",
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
        let view = self.mcp_frame.views.entry(key(spot, app)).or_default();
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
        }
        if let Some(number) = self.html.live.get(spot, attachment).map(|live| live.number) {
            self.close_live(number);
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
        self.room_for_live();
        let number = self.watch_number();
        let page = page(app, height);
        let path = html::live_path(
            &page,
            (size.width, height),
            size.scale,
            size.dark,
            size.background,
        ) + "&app=1";
        let run = Run {
            host: Host::new(&app.app, env!("CARGO_PKG_VERSION")),
            app: app.clone(),
            questions: VecDeque::new(),
            tool: None,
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
        let Some(running) = live.app.as_deref_mut() else {
            return;
        };
        let Some(view) = self.mcp_frame.views.get(&key(spot, &running.app)) else {
            return;
        };
        let context = context(view, running.tool.as_ref());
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
        self.resize_app(number, size.width, None);
        self.app_context(number);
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
        self.app_host(number, |host, context| host.receive(data, &context));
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
        let height = mcp_frame::height(said);
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let (spot, width) = (live.spot, live.size.width);
        let Some(attachment) = live.app.as_ref().map(|run| run.app.app.attachment.clone()) else {
            return;
        };
        if let Some(view) = self.mcp_frame.views.get_mut(&(spot, attachment)) {
            view.height = Some(height);
        }
        self.resize_app(number, width, Some(height));
    }

    fn close_app(&mut self, number: u64) {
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
            let answer = answer.map_err(|refusal| Refusal::Failed(refusal.text));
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
        let Some(run) = self.app_run(number) else {
            return;
        };
        run.questions.push_back(Question {
            token,
            words,
            detail,
            since: None,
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
        let pressed = matches!(ask, Ask::OpenLink { .. }) && self.html.live.pressed(number);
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
                let pane = (spot.place != Place::Side)
                    .then(|| self.with_pane(spot.pane, |main| main.thread_id().map(str::to_owned)))
                    .flatten()
                    .flatten();
                let conversation = pane.unwrap_or_else(|| shown.thread.clone());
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
            Ask::Download(files) => {
                let names: Vec<&str> = files.iter().map(Download::name).collect();
                let words = format!("Save {} from {}?", names.join(", "), shown.app.server);
                self.ask_person(number, token, words, String::new(), Allowed::Save(files));
            }
            // Only offered display modes are asked for.
            Ask::Fullscreen { .. } => {
                self.app_answer(number, token, Ok(json!("inline")));
            }
        }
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
        let info = match answer {
            Ok(info) => info,
            Err(refusal) => {
                self.app_answer(number, token, Err(Refusal::Failed(refusal.text)));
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
    pub fn app_question_shown(&mut self, number: u64, token: u32, now: Millis) {
        if let Some(run) = self.app_run(number)
            && let Some(first) = run.questions.front_mut()
            && first.token == token
        {
            first.since.get_or_insert(now);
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
        let first = run.questions.front();
        let settled = |one: &Question| one.since.is_some_and(|since| now >= since + SETTLE);
        if !first.is_some_and(|one| one.token == token && settled(one)) {
            return;
        }
        let Some(question) = run.questions.pop_front() else {
            return;
        };
        let shown = run.app.clone();
        self.html.version += 1;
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
                Some(folder) => self.app_save(number, token, folder, files.into()),
                None => self.app_refuse(number, token, "Files cannot be saved here."),
            },
        }
    }

    /// The app's words as a message of the person in the thread it is shown in.
    fn app_send(&mut self, number: u64, token: u32, text: String) {
        let Some(spot) = self.html.live.number(number).map(|live| live.spot) else {
            return;
        };
        // The pane's thread is not the one a side chat is of.
        if spot.place == Place::Side {
            self.app_refuse(number, token, "Messages are not available here.");
            return;
        }
        let sent = self.in_pane(spot.pane, |main| {
            let Some(thread) = main.thread_id().map(str::to_owned) else {
                return false;
            };
            if main.handoff_closes_composer() || main.new_draft().is_some() {
                return false;
            }
            let row = main.view.shell.thread(&thread).cloned();
            let message = Outgoing {
                context: main.with_thread_context(main.message_context(&thread, &text), &text),
                leave_plan: row.is_some_and(|row| row.plan_mode),
                queue: main.follow_up_queues(false),
                text,
                pictures: Vec::new(),
                files: Vec::new(),
                model: None,
                access: None,
            };
            main.sending(&thread, &message);
            main.act(Action::Send { thread, message });
            true
        });
        if sent == Some(true) {
            self.app_answer(number, token, Ok(Value::Null));
        } else {
            self.app_refuse(number, token, "Messages are not available here.");
        }
    }

    fn app_save(
        &mut self,
        number: u64,
        token: u32,
        folder: PathBuf,
        mut files: VecDeque<Download>,
    ) {
        // An app that was closed saves no more.
        let Some(run) = self.app_run(number) else {
            return;
        };
        let shown = run.app.clone();
        let Some(file) = files.pop_front() else {
            self.app_answer(number, token, Ok(Value::Null));
            return;
        };
        match file {
            Download::Bytes { name, bytes, .. } => {
                if bytes.len() > MOST_SAVED {
                    self.app_refuse(number, token, &format!("{name} is too large to save."));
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
                            main.app_save(number, token, folder, files);
                        }
                        Err(refusal) => {
                            main.notify(
                                Notice::error("Download failed").text(refusal.text.clone()),
                            );
                            main.app_answer(number, token, Err(Refusal::Failed(refusal.text)));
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
                            main.app_answer(number, token, Err(Refusal::Failed(refusal.text)));
                            return;
                        }
                    };
                    let Some(bytes) = mcp_frame::resource_bytes(&read["contents"][0]) else {
                        main.app_refuse(number, token, &format!("{name} has no contents."));
                        return;
                    };
                    let mime = mime.unwrap_or_else(|| "application/octet-stream".to_owned());
                    files.push_front(Download::Bytes { name, mime, bytes });
                    main.app_save(number, token, folder, files);
                });
            }
        }
    }
}
