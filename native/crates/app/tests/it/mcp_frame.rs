//! An app of an MCP server in the answer: what runs, what it may ask for and what waits for the
//! person. The server is scripted; what the app posts is made up.

use std::cell::Cell;
use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::html::{Place, Size, Spot};
use talia_native::app::{App, Server};
use talia_native::scenes;
use talia_native_client::browser::stream::Seen;
use talia_native_client::client::View;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::{Item, Kind};
use talia_native_client::{Action, Event};

use crate::{scene_timed, settle};

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| {
        [one.accessible_name, one.text, one.label]
            .into_iter()
            .flatten()
            .any(|name| name == words)
    })
}

/// What was asked of the server, and by whom, as the test goes.
#[derive(Default)]
struct Asked(Vec<Action>);

impl Asked {
    fn take(&mut self, runtime: &mut Runtime<App>) {
        let main = runtime.state.main_mut().expect("the main screen");
        let Server::Scripted(actions) = &mut main.server else {
            panic!("a scene has no server");
        };
        self.0.append(actions);
    }

    /// The oldest unanswered call of `method`.
    fn call(&mut self, runtime: &mut Runtime<App>, method: &str) -> Option<(u64, Value)> {
        self.take(runtime);
        let at = self.0.iter().position(
            |action| matches!(action, Action::Call { call, .. } if call.method == method),
        )?;
        match self.0.remove(at) {
            Action::Call { number, call } => Some((number, call.payload)),
            _ => None,
        }
    }

    /// What was told to the app since this was last asked.
    fn posted(&mut self, runtime: &mut Runtime<App>) -> Vec<Value> {
        self.take(runtime);
        let mut posted = Vec::new();
        self.0.retain(|action| {
            let Action::Tell { message, .. } = action else {
                return true;
            };
            let message: Value = serde_json::from_str(&message.0).expect("JSON");
            if message["type"] == "app" {
                posted.push(message["data"].clone());
            }
            false
        });
        posted
    }

    fn watch(&mut self, runtime: &mut Runtime<App>) -> Option<(u64, String)> {
        self.take(runtime);
        self.0.iter().find_map(|action| match action {
            Action::Watch { number, watch } => Some((*number, watch.path.clone())),
            _ => None,
        })
    }
}

fn heard(runtime: &mut Runtime<App>, event: Event) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(event);
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, value: Value) {
    let answer = Ok(value);
    heard(runtime, Event::Answered { number, answer });
}

fn posts(runtime: &mut Runtime<App>, number: u64, data: Value) {
    let message = json!({ "type": "app", "data": data });
    let seen = Seen::Said(message);
    heard(runtime, Event::Seen { number, seen });
}

fn request(id: u32, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// The app is run, as it is when it comes on screen, and has said hello.
fn run(runtime: &mut Runtime<App>, asked: &mut Asked) -> u64 {
    settle(runtime);
    let (number, path) = asked.watch(runtime).expect("the app is run");
    assert!(
        path.contains("/api/talia/page-live?thread=scene&page=scene-"),
        "{path}"
    );
    assert!(path.contains("&app=1"), "{path}");
    let seen = Seen::Open;
    heard(runtime, Event::Seen { number, seen });
    let seen = Seen::Size(72, 26);
    heard(runtime, Event::Seen { number, seen });
    let (item, payload) = asked
        .call(runtime, "orchestration.getTurnItem")
        .expect("the call of the app");
    assert_eq!(payload, json!({ "threadId": "scene", "itemId": "call" }));
    let output = json!({ "result": { "content": [{ "type": "text", "text": "noon" }] } });
    answer(
        runtime,
        item,
        json!({ "item": { "input": { "port": "north" }, "output": output } }),
    );
    posts(runtime, number, request(1, "ui/initialize", json!({})));
    let ready = json!({ "jsonrpc": "2.0", "method": "ui/notifications/initialized" });
    posts(runtime, number, ready);
    let posted = asked.posted(runtime);
    let methods: Vec<&str> = posted
        .iter()
        .filter_map(|one| one["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        [
            "ui/notifications/tool-input",
            "ui/notifications/tool-result"
        ],
        "{posted:?}"
    );
    assert_eq!(posted[0]["result"]["hostContext"]["displayMode"], "inline");
    number
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

// Each test has its own time: they run at once.
thread_local!(static LATER: Cell<i64> = const { Cell::new(0) });

fn clock() -> i64 {
    scenes::NOW + LATER.get()
}

/// A new question takes no press at once.
fn wait(runtime: &mut Runtime<App>) {
    settle(runtime);
    LATER.set(LATER.get() + 1_000);
    runtime.frame(1.0);
}

#[test]
fn a_tool_that_changes_something_waits_for_the_person() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let call = json!({ "name": "raise", "arguments": { "gate": 2 } });
    posts(&mut runtime, number, request(2, "tools/call", call));
    let (info, payload) = asked
        .call(&mut runtime, "mcpApps.toolInfo")
        .expect("toolInfo");
    assert_eq!(
        payload["name"], "tides",
        "the app's own tool, asked at the start"
    );
    answer(
        &mut runtime,
        info,
        json!({ "callable": true, "readOnly": true, "tool": {} }),
    );
    let (info, payload) = asked
        .call(&mut runtime, "mcpApps.toolInfo")
        .expect("toolInfo");
    assert_eq!(payload["name"], "raise");
    answer(
        &mut runtime,
        info,
        json!({ "callable": true, "readOnly": false }),
    );
    assert!(says(&runtime, "Allow harbour to run raise?"));
    assert_eq!(asked.call(&mut runtime, "mcpApps.callTool"), None);
    wait(&mut runtime);
    press(&mut runtime, "allow");
    let (done, payload) = asked
        .call(&mut runtime, "mcpApps.callTool")
        .expect("callTool");
    assert_eq!(payload["arguments"], json!({ "gate": 2 }));
    assert!(!says(&runtime, "Allow harbour to run raise?"));
    answer(&mut runtime, done, json!({ "content": [] }));
    let posted = asked.posted(&mut runtime);
    assert!(
        posted
            .iter()
            .any(|one| one["id"] == 2 && one["result"]["content"] == json!([]))
    );
}

#[test]
fn what_is_declined_is_not_done_and_a_hidden_tool_is_not_run() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    asked
        .call(&mut runtime, "mcpApps.toolInfo")
        .expect("the app's own tool");
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, number, request(2, "ui/message", words));
    assert!(says(&runtime, "Send this message from harbour?"));
    wait(&mut runtime);
    press(&mut runtime, "decline");
    let posted = asked.posted(&mut runtime);
    assert_eq!(posted[0]["error"]["message"], "Declined by the user.");
    asked.take(&mut runtime);
    assert!(!asked.0.iter().any(|one| matches!(one, Action::Send { .. })));

    let call = json!({ "name": "secret" });
    posts(&mut runtime, number, request(3, "tools/call", call));
    let (info, _) = asked
        .call(&mut runtime, "mcpApps.toolInfo")
        .expect("toolInfo");
    answer(
        &mut runtime,
        info,
        json!({ "callable": false, "readOnly": true }),
    );
    let posted = asked.posted(&mut runtime);
    assert_eq!(
        posted[0]["error"]["message"],
        "This app cannot call that tool."
    );
    assert_eq!(asked.call(&mut runtime, "mcpApps.callTool"), None);

    // A link without a press.
    let link = json!({ "url": "https://example.org/" });
    posts(&mut runtime, number, request(4, "ui/open-link", link));
    let posted = asked.posted(&mut runtime);
    assert_eq!(
        posted[0]["error"]["message"],
        "Links open only from a click in the app."
    );
}

#[test]
fn a_message_is_sent_once_it_is_allowed() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, number, request(2, "ui/message", words));
    wait(&mut runtime);
    press(&mut runtime, "allow");
    asked.take(&mut runtime);
    let sent: Vec<&str> = (asked.0.iter())
        .filter_map(|one| match one {
            Action::Send { message, .. } => Some(message.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, ["hello"]);
}

#[test]
fn an_app_closes_itself_and_comes_back_by_hand() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let close = json!({ "jsonrpc": "2.0", "method": "ui/notifications/request-teardown" });
    posts(&mut runtime, number, close);
    assert!(says(&runtime, "The harbour app was closed"));
    asked.take(&mut runtime);
    assert!(
        asked
            .0
            .iter()
            .any(|one| matches!(one, Action::Unwatch { number: n } if *n == number))
    );
    asked.0.clear();
    press(&mut runtime, "show-app");
    assert!(asked.watch(&mut runtime).is_some());
    // What the closed one asked for and was answered late lands nowhere.
    posts(&mut runtime, number, request(9, "ping", json!({})));
    assert!(asked.posted(&mut runtime).is_empty());
}

/// The rectangle of what has a key that begins so.
fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        let it = one.key.as_deref();
        it.is_some_and(|it| it.starts_with(key))
    });
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

fn apart(above: [f32; 4], below: [f32; 4]) -> bool {
    above[1] + above[3] <= below[1] + 0.5
}

#[test]
fn a_question_stands_under_the_app_and_apart_from_it() {
    let mut runtime = scene_timed("mcp-app-asks", clock);
    settle(&mut runtime);
    let held = rect(&runtime, "held");
    let question = rect(&runtime, "app-question-");
    assert!(held[3] >= 300.0, "the app has its own room: {held:?}");
    assert!(apart(held, question), "{held:?} {question:?}");
    let next = rect(&runtime, "after");
    assert!(apart(question, next), "{question:?} {next:?}");
}

/// The words of the only message the app had sent.
fn sent(asked: &mut Asked, runtime: &mut Runtime<App>) -> Option<(String, Outgoing)> {
    asked.take(runtime);
    asked.0.iter().find_map(|one| match one {
        Action::Send { thread, message } => Some((thread.clone(), message.clone())),
        _ => None,
    })
}

#[test]
fn a_long_message_is_read_before_it_is_allowed_and_is_queued_with_nothing_attached() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let text = format!("{}t3-context://thread/other", "line\n".repeat(30));
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": text }] });
    posts(
        &mut runtime,
        number,
        request(2, "ui/message", words.clone()),
    );
    assert!(says(
        &runtime,
        "More follows. Look at all of it before you allow it."
    ));
    assert!(!says(&runtime, "Allow"));
    wait(&mut runtime);
    press(&mut runtime, "show-all");
    // The buttons moved: the press that follows at once is not for them.
    press(&mut runtime, "allow");
    assert_eq!(sent(&mut asked, &mut runtime), None);
    wait(&mut runtime);
    press(&mut runtime, "allow");
    let (thread, message) = sent(&mut asked, &mut runtime).expect("sent");
    assert!(message.queue);
    assert_eq!(message.context, None);
    assert!(
        asked.posted(&mut runtime).is_empty(),
        "not before the server took it"
    );
    let reason = "No connection.".to_owned();
    heard(
        &mut runtime,
        Event::NotSent {
            thread,
            message,
            reason,
            maybe_arrived: true,
        },
    );
    let posted = asked.posted(&mut runtime);
    assert_eq!(posted[0]["id"], 2);
    let why = posted[0]["error"]["message"].as_str().unwrap_or_default();
    assert!(why.ends_with("It may have arrived."), "{posted:?}");
    assert!(says(&runtime, "The app's message may not have been sent"));
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(!main.draft.text.contains("line"), "{}", main.draft.text);
}

#[test]
fn the_app_does_not_move_a_question_and_a_closed_app_runs_nothing() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, number, request(2, "ui/message", words));
    wait(&mut runtime);
    let before = rect(&runtime, "app-question-");
    let taller = json!({ "jsonrpc": "2.0", "method": "ui/notifications/size-changed", "params": { "height": 900 } });
    posts(&mut runtime, number, taller);
    assert_eq!(rect(&runtime, "app-question-"), before);
    press(&mut runtime, "decline");
    assert!(
        rect(&runtime, "held")[3] > 800.0,
        "the height that waited is taken"
    );

    let call = json!({ "name": "raise" });
    posts(&mut runtime, number, request(3, "tools/call", call));
    let (info, _) = asked
        .call(&mut runtime, "mcpApps.toolInfo")
        .expect("the app's own");
    answer(&mut runtime, info, json!({ "callable": true, "tool": {} }));
    let (info, _) = asked
        .call(&mut runtime, "mcpApps.toolInfo")
        .expect("toolInfo");
    let close = json!({ "jsonrpc": "2.0", "method": "ui/notifications/request-teardown" });
    posts(&mut runtime, number, close);
    answer(
        &mut runtime,
        info,
        json!({ "callable": true, "readOnly": true }),
    );
    assert_eq!(asked.call(&mut runtime, "mcpApps.callTool"), None);
}

#[test]
fn one_allow_saves_only_so_many_files() {
    let mut runtime = scene_timed("mcp-app", clock);
    // Nothing is written: the scripted server is asked to.
    runtime.state.downloads = Some("/nowhere".into());
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let files: Vec<Value> = (0..7)
        .map(|n| json!({ "type": "resource", "resource": { "uri": format!("ui://x/{n}.txt"), "text": "x" } }))
        .collect();
    posts(
        &mut runtime,
        number,
        request(2, "ui/download-file", json!({ "contents": files })),
    );
    wait(&mut runtime);
    press(&mut runtime, "allow");
    let mut saved = Vec::new();
    loop {
        asked.take(&mut runtime);
        let at = asked
            .0
            .iter()
            .position(|one| matches!(one, Action::Save { .. }));
        let Some(Action::Save { number, name, .. }) = at.map(|at| asked.0.remove(at)) else {
            break;
        };
        saved.push(name);
        answer(
            &mut runtime,
            number,
            json!(format!("/saved/{}", saved.len())),
        );
    }
    assert_eq!(saved, ["0.txt", "1.txt", "2.txt", "3.txt", "4.txt"]);
    assert!(says(&runtime, "Save 5.txt, 6.txt from harbour?"));
}

/// Asks for a display mode, and what the app is told.
fn mode(runtime: &mut Runtime<App>, asked: &mut Asked, number: u64, mode: &str) -> Value {
    let params = json!({ "mode": mode });
    posts(
        runtime,
        number,
        request(9, "ui/request-display-mode", params),
    );
    let posted = asked.posted(runtime);
    let answer = posted.iter().find(|one| one["id"] == 9).expect("an answer");
    answer["result"]["mode"].clone()
}

fn full(runtime: &mut Runtime<App>) -> bool {
    let main = runtime.state.main_mut().expect("the main screen");
    main.full_app().is_some()
}

#[test]
fn an_app_fills_the_window_after_a_press_and_until_a_question() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    assert_eq!(
        mode(&mut runtime, &mut asked, number, "fullscreen"),
        "inline"
    );
    assert!(!full(&mut runtime), "not without a press in the app");

    let app = format!("live-page-{number}");
    press(&mut runtime, &app);
    assert_eq!(
        mode(&mut runtime, &mut asked, number, "fullscreen"),
        "fullscreen"
    );
    assert!(full(&mut runtime));
    assert!(says(&runtime, "Shown full screen"));
    assert!(rect(&runtime, &app)[3] > 500.0, "as high as the window");

    press(&mut runtime, "leave-full");
    assert!(!full(&mut runtime));
    let posted = asked.posted(&mut runtime);
    let back = posted
        .iter()
        .any(|one| one["params"]["displayMode"] == "inline");
    assert!(back, "{posted:?}");
    assert!(rect(&runtime, &app)[3] < 500.0, "the height it had");

    wait(&mut runtime);
    press(&mut runtime, &app);
    mode(&mut runtime, &mut asked, number, "fullscreen");
    assert!(full(&mut runtime));
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, number, request(2, "ui/message", words));
    assert!(!full(&mut runtime), "the question is in the answer");
    assert!(says(&runtime, "Send this message from harbour?"));
    press(&mut runtime, &app);
    assert_eq!(
        mode(&mut runtime, &mut asked, number, "fullscreen"),
        "inline"
    );
}

#[test]
fn an_app_in_a_side_chat_writes_to_the_side_chat() {
    let mut runtime = scene_timed("mcp-app-side", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, number, request(2, "ui/message", words));
    wait(&mut runtime);
    press(&mut runtime, "allow");
    let (thread, message) = sent(&mut asked, &mut runtime).expect("sent");
    assert_eq!(thread, "aside");
    assert!(message.queue);
    heard(
        &mut runtime,
        Event::Sent {
            thread,
            message,
            sequence: 3,
        },
    );
    let posted = asked.posted(&mut runtime);
    assert_eq!(posted[0]["id"], 2);
    assert!(posted[0]["result"].is_object(), "{posted:?}");

    let note = json!({ "content": [{ "type": "text", "text": "noted" }] });
    let update = request(3, "ui/update-model-context", note);
    posts(&mut runtime, number, update);
    let (_, payload) = asked
        .call(&mut runtime, "mcpApps.updateModelContext")
        .expect("the note");
    assert_eq!(payload["conversationThreadId"], "aside");
    assert_eq!(payload["threadId"], "scene");
}

/// Into full screen: a press in the app, then the app asks for it.
fn fill(runtime: &mut Runtime<App>, asked: &mut Asked, number: u64) -> Value {
    wait(runtime);
    press(runtime, &format!("live-page-{number}"));
    mode(runtime, asked, number, "fullscreen")
}

/// The server's next view of things, changed by `change`, with no event beside it.
fn view(runtime: &mut Runtime<App>, change: impl FnOnce(&mut View, &str)) {
    let main = runtime.state.main_mut().expect("the main screen");
    let id = main.thread_id().expect("a thread").to_owned();
    let mut view = main.view.clone();
    change(&mut view, &id);
    main.show_at_once(view);
    settle(runtime);
}

fn add_item(view: &mut View, item: Item) {
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    items.push(Arc::new(item));
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
}

#[test]
fn what_waits_in_the_thread_ends_a_full_screen_without_an_event() {
    let mut other = scene_timed("approval", clock);
    let main = other.state.main_mut().expect("the main screen");
    let items = &main.view.thread.as_ref().expect("a thread").items;
    let approval = items
        .iter()
        .find(|item| matches!(&item.kind, Kind::Approval(one) if one.waiting.pending))
        .map(|item| (**item).clone())
        .expect("an approval");

    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    view(&mut runtime, |view, _| add_item(view, approval));
    assert!(!full(&mut runtime), "an approval waits underneath");
    assert_eq!(fill(&mut runtime, &mut asked, number), "inline");

    // A secret that is asked for is told by the list only.
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    view(&mut runtime, |view, id| {
        let shell = Arc::make_mut(&mut view.shell);
        for row in &mut shell.threads {
            if row.id == id {
                Arc::make_mut(row).state = ThreadState::NeedsInput;
            }
        }
    });
    assert!(!full(&mut runtime), "a secret waits underneath");
}

#[test]
fn no_app_fills_the_window_over_another_apps_question() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let first = run(&mut runtime, &mut asked);
    let other = "scene-1f8fad5b-d9cb-469f-a165-70867728950e-html";
    view(&mut runtime, |view, _| {
        let thread = view.thread.as_ref().expect("a thread");
        let app = thread
            .items
            .iter()
            .find(|item| matches!(item.kind, Kind::App(_)))
            .expect("the app");
        let mut item = (**app).clone();
        item.id = "mcp-app:other".into();
        if let Kind::App(app) = &mut item.kind {
            other.clone_into(&mut app.app.attachment);
        }
        add_item(view, item);
    });
    // As when it comes on screen.
    let main = runtime.state.main_mut().expect("the main screen");
    let shown = main
        .thread()
        .into_iter()
        .flat_map(|thread| thread.items.iter())
        .find_map(|item| match &item.kind {
            Kind::App(app) if app.app.attachment == other => Some((**app).clone()),
            _ => None,
        })
        .expect("the second app");
    let spot = Spot {
        pane: main.pane(),
        place: Place::Conversation,
    };
    let size = Size {
        width: 600,
        scale: 1,
        dark: false,
        background: 0xff_ffff,
    };
    main.app_laid_out(spot, &shown, size, json!({}));
    main.run_app(spot, &shown, true);
    settle(&mut runtime);
    asked.take(&mut runtime);
    let second = asked
        .0
        .iter()
        .find_map(|action| match action {
            Action::Watch { number, watch } if watch.path.contains("1f8fad5b") => Some(*number),
            _ => None,
        })
        .expect("the second app is run");
    heard(
        &mut runtime,
        Event::Seen {
            number: second,
            seen: Seen::Open,
        },
    );
    posts(&mut runtime, second, request(1, "ui/initialize", json!({})));

    assert_eq!(fill(&mut runtime, &mut asked, first), "fullscreen");
    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, second, request(2, "ui/message", words));
    assert!(!full(&mut runtime), "another app's question ends it");
    // Leaving on its own say does not ready the Allow underneath: none lay there.
    assert_eq!(fill(&mut runtime, &mut asked, first), "inline");
    assert!(!full(&mut runtime));
}

#[test]
fn escape_and_a_teardown_go_back_into_the_answer_and_keys_do_nothing_behind() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);

    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    let app = format!("live-page-{number}");
    press(&mut runtime, &app);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!full(&mut runtime), "Escape is the person's");

    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    let mut palette = KeyEvent::from(Key::Command('k'));
    palette.mods.cmd = true;
    runtime.key(palette.clone());
    settle(&mut runtime);
    assert!(full(&mut runtime));
    assert!(!palette_open(&runtime), "nothing opens behind it");

    let teardown = json!({ "jsonrpc": "2.0", "method": "ui/notifications/request-teardown" });
    posts(&mut runtime, number, teardown);
    assert!(!full(&mut runtime));
    assert!(!says(&runtime, "The harbour app was closed"));
    // Back in the answer the same key works again.
    runtime.key(palette);
    settle(&mut runtime);
    assert!(palette_open(&runtime));
}

#[test]
fn a_side_chats_app_does_not_pass_to_the_next_side_chat() {
    let mut runtime = scene_timed("mcp-app-side", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");

    let main = runtime.state.main_mut().expect("the main screen");
    main.open_side_chat("other");
    settle(&mut runtime);
    assert!(!full(&mut runtime));
    asked.take(&mut runtime);
    let closed = asked
        .0
        .iter()
        .any(|action| matches!(action, Action::Unwatch { number: one } if *one == number));
    assert!(closed, "the app of the side chat that is gone is closed");
}

fn palette_open(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    main.palette().is_some()
}

#[test]
fn a_question_is_not_lost_when_the_full_apps_row_has_scrolled_away() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    let main = runtime.state.main_mut().expect("the main screen");
    let spot = Spot {
        pane: main.pane(),
        place: Place::Conversation,
    };
    // As when the list drops the row.
    main.app_gone(spot, "scene-0f8fad5b-d9cb-469f-a165-70867728950e-html");
    assert!(
        main.full_app().is_some(),
        "it stays for as long as it fills"
    );

    let words = json!({ "role": "user", "content": [{ "type": "text", "text": "hello" }] });
    posts(&mut runtime, number, request(2, "ui/message", words));
    assert!(!full(&mut runtime));
    assert!(says(&runtime, "The harbour app asks something"));
    asked.take(&mut runtime);
    let closed = asked
        .0
        .iter()
        .any(|action| matches!(action, Action::Unwatch { .. }));
    assert!(!closed, "its question is not thrown away");

    // The person goes to another thread: it ends there.
    view(&mut runtime, |view, id| {
        let shell = Arc::make_mut(&mut view.shell);
        let row = shell.threads.iter().find(|row| row.id == id);
        let mut other = (**row.expect("the row")).clone();
        "next".clone_into(&mut other.id);
        shell.threads.push(Arc::new(other));
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("next");
    view(&mut runtime, |_, _| {});
    asked.take(&mut runtime);
    let closed = asked
        .0
        .iter()
        .any(|action| matches!(action, Action::Unwatch { number: one } if *one == number));
    assert!(closed, "an app does not outlast its thread");
}

#[test]
fn one_press_fills_the_window_once_and_the_full_app_gets_its_own_keys() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let app = format!("live-page-{number}");
    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    // A press in the app while it is full, then the person leaves.
    press(&mut runtime, &app);
    press(&mut runtime, "leave-full");
    assert_eq!(
        mode(&mut runtime, &mut asked, number, "fullscreen"),
        "inline"
    );

    assert_eq!(fill(&mut runtime, &mut asked, number), "fullscreen");
    press(&mut runtime, &app);
    asked.take(&mut runtime);
    asked.0.clear();
    let mut undo = KeyEvent::from(Key::Command('z'));
    undo.mods.cmd = true;
    let mut palette = KeyEvent::from(Key::Command('k'));
    palette.mods.cmd = true;
    runtime.key(undo);
    runtime.key(palette);
    settle(&mut runtime);
    assert!(!palette_open(&runtime), "nothing opens behind it");
    asked.take(&mut runtime);
    let told = |key: &str| {
        let key = format!("\"key\":\"{key}\"");
        let tells = |action: &Action| match action {
            Action::Tell { message, .. } => message.0.contains(&key),
            _ => false,
        };
        asked.0.iter().any(tells)
    };
    assert!(told("z") && told("k"), "the app's keys are its own");
}

/// Writes the clipboard: what was taken, and what the app was told.
fn writes(
    runtime: &mut Runtime<App>,
    asked: &mut Asked,
    number: u64,
    command: bool,
) -> (Option<String>, bool) {
    let mut data = json!({ "talia/clipboard": "words", "talia/id": 7 });
    if command {
        data["talia/command"] = json!(true);
    }
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_time(clock());
    posts(runtime, number, data);
    let posted = asked.posted(runtime);
    let answer = posted.iter().find(|one| one["talia/copied"] == 7);
    let ok = answer.expect("an answer")["ok"] == true;
    // What the window would take has been handed to it by now, or waits.
    let main = runtime.state.main_mut().expect("the main screen");
    (main.take_page_copy(), ok)
}

#[test]
fn an_app_that_did_not_declare_it_writes_only_with_the_copy_command() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let app = format!("live-page-{number}");
    press(&mut runtime, &app);
    let refused = writes(&mut runtime, &mut asked, number, false);
    assert_eq!(refused, (None, false));
    press(&mut runtime, &app);
    let taken = writes(&mut runtime, &mut asked, number, true);
    assert_eq!(taken, (Some("words".to_owned()), true));
}

#[test]
fn an_app_that_declared_it_writes_once_for_a_press() {
    let mut runtime = scene_timed("mcp-app-copier", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let app = format!("live-page-{number}");
    let refused = (None, false);
    let taken = (Some("words".to_owned()), true);
    assert_eq!(writes(&mut runtime, &mut asked, number, false), refused);

    press(&mut runtime, &app);
    assert_eq!(writes(&mut runtime, &mut asked, number, false), taken);
    assert_eq!(writes(&mut runtime, &mut asked, number, false), refused);

    // Space presses a focused button.
    runtime.key(KeyEvent::from(Key::Text(" ".into())));
    settle(&mut runtime);
    assert_eq!(writes(&mut runtime, &mut asked, number, false), taken);

    press(&mut runtime, &app);
    LATER.set(LATER.get() + 6_000);
    assert_eq!(writes(&mut runtime, &mut asked, number, false), refused);
}

#[test]
fn an_app_a_server_cannot_run_says_it_needs_a_newer_one() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    let seen = Seen::Over {
        code: talia_native_client::browser::stream::NOT_SERVED,
        reason: String::new(),
    };
    heard(&mut runtime, Event::Seen { number, seen });
    let mut names = runtime.elements().into_iter();
    assert!(names.any(|one| {
        [one.accessible_name, one.text, one.label]
            .into_iter()
            .flatten()
            .any(|words| words.contains("needs a newer talia server"))
    }));
}

#[test]
fn an_app_hears_the_place_and_gets_a_border_only_where_it_asks() {
    let mut runtime = scene_timed("mcp-app", clock);
    let mut asked = Asked::default();
    let number = run(&mut runtime, &mut asked);
    posts(&mut runtime, number, request(7, "ui/initialize", json!({})));
    let posted = asked.posted(&mut runtime);
    let answer = posted.iter().find(|one| one["id"] == 7).expect("answered");
    let context = &answer["result"]["hostContext"];
    let (zone, locale) = talia_native_client::time::system_place();
    assert_eq!(context["timeZone"], json!(zone));
    assert_eq!(context["locale"], json!(locale));
}
