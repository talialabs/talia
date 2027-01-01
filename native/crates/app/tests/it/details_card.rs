//! The parts of the details card: dev servers, automations, tasks, repositories, load, context.

use std::io::{BufRead as _, BufReader};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::details_card::WATCHES;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native::scenes::NOW;
use talia_native::{SIZE, host_with};
use talia_native_client::browser::stream::Seen;
use talia_native_client::connection::State;
use talia_native_client::details_card::forward::Forward;
use talia_native_client::send::Outgoing;
use talia_native_client::{Action, Event, News, Refusal, Store, View};
use talia_native_testing::{Home, PATIENCE, PROJECT, Server as Talia, ask, call};

use crate::send_flow::{
    LAUNCH, MADE, Start, WORDS, answer, asked, list_has_it, thread_is_read, time_goes_on,
};
use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, scene, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

/// The calls of one method that the app has asked for: their numbers and payloads.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let of = |action: &Action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(of).collect()
}

fn forwards(runtime: &Runtime<App>) -> Vec<(u64, Forward)> {
    let of = |action: &Action| match action {
        Action::Forward { number, forward } => Some((*number, *forward)),
        _ => None,
    };
    actions(runtime).iter().filter_map(of).collect()
}

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").heard(event);
    });
    settle(runtime);
}

fn told(runtime: &mut Runtime<App>, number: u64, value: Value) {
    let seen = Seen::Said(value);
    hear(runtime, Event::Seen { number, seen });
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(
        runtime.find(key).is_some(),
        "no {key}: {:?}",
        names(runtime)
    );
    runtime.click(key);
    settle(runtime);
}

fn names(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|element| element.accessible_name)
        .collect()
}

fn has(runtime: &Runtime<App>, name: &str) -> bool {
    names(runtime).iter().any(|one| one == name)
}

#[test]
fn the_contexts_parts_are_listed_and_put_away() {
    let mut runtime = scene("details-context");
    let head = "Context: 61k / 200k tokens, 31% used";
    for wanted in [
        head,
        "Messages: 42,500",
        "System tools: 11,900",
        "talia tools: 2,100",
        "Used / max: 61,400 / 200,000",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    press(&mut runtime, "context-parts");
    assert!(has(&runtime, head));
    assert!(!has(&runtime, "Messages: 42,500"), "{:?}", names(&runtime));
    press(&mut runtime, "context-parts");
    assert!(has(&runtime, "Messages: 42,500"), "{:?}", names(&runtime));
}

/// The line of the context stands from the key that starts a thread, and not only once the thread is
/// read: what is below it makes no room for it then.
#[test]
fn the_contexts_line_has_its_place_from_the_key_on() {
    let line = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| !one.exiting && one.key.as_deref() == Some("context-parts"))
    };
    let start = Start::default();
    let mut runtime = start.written();
    assert!(line(&runtime).is_none(), "nothing was started");
    start.send(&mut runtime);
    let first = line(&runtime).expect("from the key on");
    assert_eq!(first.accessible_name.as_deref(), Some("Context"));
    assert_ne!(first.role, "button", "nothing to open yet");
    let stands = |runtime: &mut Runtime<App>, what: &str| {
        for frame in 0..12 {
            time_goes_on(runtime);
            runtime.frame(FRAME);
            let now = line(runtime).unwrap_or_else(|| panic!("{what}, frame {frame}: gone"));
            let same = (now.rect[1] - first.rect[1]).abs() < 0.5
                && (now.rect[3] - first.rect[3]).abs() < 0.5;
            assert!(same, "{what}, frame {frame}: {:?}", now.rect);
        }
    };
    stands(&mut runtime, "on its way");
    let (_, launch) = asked(&runtime, LAUNCH).expect("a launch");
    let id = launch.payload["initialMessage"]["messageId"].as_str();
    let message = Outgoing {
        id: id.expect("its id").to_owned(),
        text: WORDS.to_owned(),
        ..Outgoing::default()
    };
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    stands(&mut runtime, "the server has it");
    list_has_it(&mut runtime, None);
    stands(&mut runtime, "the list has it");
    thread_is_read(&mut runtime, &message);
    stands(&mut runtime, "it is read");
    let read = line(&runtime).and_then(|one| one.accessible_name);
    assert!(read.is_some_and(|name| name.starts_with("Context: ")));
}

#[test]
fn a_threads_servers_are_listed_and_one_is_stopped_once() {
    let mut runtime = scene("details-servers");
    for wanted in [
        "Servers, 5 running",
        "localhost:3000 node",
        "localhost:8000 Agent",
        "localhost:8080 Terminal",
        "Show 1 more",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    assert!(!has(&runtime, "localhost:9100 node"), "another thread's");
    press(&mut runtime, "servers-more");
    assert!(has(&runtime, "localhost:9000 caddy"));
    assert!(has(&runtime, "Show less"));

    let stop = "server:Some(4101):localhost:3000/stop-server";
    press(&mut runtime, stop);
    let stops = calls(&runtime, "preview.stopLocalServer");
    assert_eq!(stops.len(), 1, "it asks nothing first, as the web app");
    assert_eq!(stops[0].1, json!({"pid": 4101, "port": 3000}));
    // One at a time.
    runtime.click("server:Some(4102):localhost:5173/stop-server");
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "preview.stopLocalServer").len(), 1);

    let refusal = Refusal {
        tag: "PreviewStopLocalServerError".into(),
        text: json!({"_tag": "PreviewStopLocalServerError", "reason": "not-found"}).to_string(),
    };
    let number = stops[0].0;
    let answer = Err(refusal);
    hear(&mut runtime, Event::Answered { number, answer });
    let said = runtime.state.main().expect("a screen").notices_said();
    assert_eq!(said[0].1, "Could not stop server");
    assert_eq!(
        said[0].2.as_deref(),
        Some("This server is no longer running.")
    );
    press(&mut runtime, "server:Some(4102):localhost:5173/stop-server");
    assert_eq!(calls(&runtime, "preview.stopLocalServer").len(), 2);
}

#[test]
fn a_press_opens_the_server_in_the_browser_panel() {
    let mut runtime = scene("details-servers");
    press(&mut runtime, "server:Some(4101):localhost:3000/open-server");
    let opened = calls(&runtime, "preview.open");
    assert_eq!(opened[0].1["url"], "http://localhost:3000/");
    assert_eq!(opened[0].1["threadId"], "t1");
}

#[test]
fn a_port_is_forwarded_and_the_forward_is_stopped() {
    let mut runtime = scene("details-servers");
    let first = "server:Some(4101):localhost:3000/forward-server";
    press(&mut runtime, first);
    let asked = forwards(&runtime);
    let (number, forward) = *asked.last().expect("a forward");
    assert_eq!(forward, Forward::Port(3000));
    // One that is being made does not hold up another, and can be stopped.
    let second = "server:Some(4102):localhost:5173/forward-server";
    press(&mut runtime, second);
    let (other, forward) = *forwards(&runtime).last().expect("a forward");
    assert_eq!(forward, Forward::Port(5173));
    assert!(has(&runtime, "Stop forwarding localhost:5173"));
    press(&mut runtime, second);
    let is_stopped = |runtime: &Runtime<App>, number: u64| {
        let mut all = actions(runtime).iter();
        all.any(|action| matches!(action, Action::Unwatch { number: one } if *one == number))
    };
    assert!(is_stopped(&runtime, other) && !is_stopped(&runtime, number));
    assert!(has(&runtime, "Forward localhost:5173 to this machine"));

    told(&mut runtime, number, json!({"listening": 3001}));
    assert!(has(&runtime, "localhost:3000 Forwarded to :3001"));
    assert!(has(&runtime, "Stop forwarding localhost:3000"));
    press(&mut runtime, first);
    assert!(is_stopped(&runtime, number));
    assert!(has(&runtime, "localhost:3000 node"));

    press(&mut runtime, first);
    let (number, _) = *forwards(&runtime).last().expect("a forward");
    told(&mut runtime, number, json!({"failed": "same-machine"}));
    let said = runtime.state.main().expect("a screen").notices_said();
    assert_eq!(said[0].1, "Could not forward port 3000");
    assert_eq!(
        said[0].2.as_deref(),
        Some("This environment runs on this computer, so localhost:3000 already reaches it.")
    );
    assert!(has(&runtime, "Forward localhost:3000 to this machine"));
}

#[test]
fn a_server_on_this_computer_is_not_offered_to_be_forwarded() {
    let mut runtime = scene("details-servers");
    let probe = forwards(&runtime)[0];
    assert_eq!(probe.1, Forward::Probe);
    told(&mut runtime, probe.0, json!({"shares": true}));
    assert!(!has(&runtime, "Forward localhost:3000 to this machine"));
    assert!(has(&runtime, "Stop localhost:3000"));
}

#[test]
fn a_closed_section_stays_closed() {
    let mut runtime = scene("details-servers");
    press(&mut runtime, "section-Servers/section-heading");
    assert!(!has(&runtime, "localhost:3000 node"));
    assert!(has(&runtime, "Servers, 5 running"));
    press(&mut runtime, "section-Servers/section-heading");
    assert!(has(&runtime, "localhost:3000 node"));
}

/// A program that listens, as one the agent of `thread` started: in a process group of its own, with
/// the variable agents start their jobs with.
struct Listener(Child);

impl Listener {
    fn start(thread: &str) -> (Self, u16) {
        const PROGRAM: &str = "\
import http.server
server = http.server.HTTPServer(('127.0.0.1', 0), http.server.SimpleHTTPRequestHandler)
print(server.server_address[1], flush=True)
server.serve_forever()
";
        let mut child = Command::new("python3")
            .args(["-c", PROGRAM])
            .env("T3CODE_THREAD_ID", thread)
            .current_dir(std::env::temp_dir())
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("python3");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("a pipe"))
            .read_line(&mut line)
            .expect("its port");
        let port = line.trim().parse().expect("a port");
        (Self(child), port)
    }

    fn ended(&mut self) -> bool {
        self.0.try_wait().is_ok_and(|status| status.is_some())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // By its own process, if the test did not get as far as stopping it.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn an_agents_server_is_opened_and_stopped_from_the_card() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let browser = home.browser();
    // Its servers are looked for on the whole computer, where this test may run a second time.
    let thread = format!("one-{}", std::process::id());
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server
            .create_thread(&session, &thread, "First thread")
            .await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let (mut listener, port) = Listener::start(&thread);
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);

    let found = |runtime: &Runtime<App>| {
        let listed = runtime.state.main().is_some_and(|main| {
            (main.thread_servers().iter()).any(|one| one.port == port && main.may_stop_server(one))
        });
        listed
            && names(runtime)
                .iter()
                .any(|one| one.starts_with(&format!("localhost:{port} ")))
    };
    until(&mut runtime, "the server on the card", found);
    let listed = runtime.state.main().expect("a screen").thread_servers();
    let pid = listed[0].pid.expect("a process");
    let key = format!("server:Some({pid}):{}", listed[0].address());

    if browser {
        runtime.click(&format!("{key}/open-server"));
        until(&mut runtime, "a browser tab on it", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| {
                matches!(main.surface(), Some(talia_native::app::right::Surface::Browser(tab))
                    if main.browser_tab(tab).is_some_and(|tab| tab.url.contains(&port.to_string())))
            })
        });
        // Side by side with something there is no card.
        crate::beside::toggle(&mut runtime);
        until(&mut runtime, "the card again", found);
    }
    runtime.click(&format!("{key}/stop-server"));
    until(&mut runtime, "the end of the program", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread_servers().is_empty())
    });
    assert!(listener.ended(), "the row is gone, the program too");
    let said = runtime.state.main().expect("a screen").notices_said();
    assert!(said.is_empty(), "{said:?}");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Runs the row of the palette named so, by the keys: it may stand below what is shown.
fn pick(runtime: &mut Runtime<App>, title: &str) {
    let app = &runtime.state;
    let main = app.main().expect("the main screen");
    let listed = main.palette_listed(app.appearance(), NOW);
    let entries = listed.groups.iter().flat_map(|group| &group.entries);
    let names: Vec<String> = { entries.clone() }
        .map(talia_native::app::palette::Entry::name)
        .collect();
    let index = names.iter().position(|name| name == title);
    let index = index.unwrap_or_else(|| panic!("no {title}: {names:?}"));
    let command = entries.map(|entry| entry.command.clone()).nth(index);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.palette_point(index);
        // As the keys do: a server that has just connected still brings rows.
        main.palette_hold(&command.expect("its command"));
    });
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

/// `commandPalette.toggle`, by its keys.
fn open_palette(runtime: &mut Runtime<App>) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let key = Key::Command('k');
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

#[test]
fn a_forward_whose_server_has_ended_is_stopped_from_the_palette() {
    let mut runtime = scene("details-servers-forwarded");
    let made = forwards(&runtime).into_iter();
    let (number, _) = { made.into_iter() }
        .find(|(_, forward)| *forward == Forward::Port(3000))
        .expect("a forward");
    servers_now(&mut runtime, &[]);
    assert!(!has(&runtime, "localhost:3000 Forwarded to :3001"));

    open_palette(&mut runtime);
    pick(&mut runtime, "Forwarded ports");
    pick(&mut runtime, "localhost:3001");
    pick(&mut runtime, "Stop forwarding");
    let stopped = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unwatch { number: of } if *of == number));
    assert!(stopped);
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.forwarded_to(3000), None);
}

#[test]
fn a_forward_that_is_being_made_is_stopped_from_the_palette() {
    let mut runtime = scene("details-servers");
    // One of a dev server, and one that has no row in the card.
    for port in [3000, 7000] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.forward_port(port, None);
        });
        settle(&mut runtime);
        let (number, forward) = *forwards(&runtime).last().expect("a forward");
        assert_eq!(forward, Forward::Port(port));
        open_palette(&mut runtime);
        pick(&mut runtime, "Forwarded ports");
        pick(&mut runtime, &format!("Stop forwarding localhost:{port}"));
        let mut all = actions(&runtime).iter();
        assert!(
            all.any(|action| matches!(action, Action::Unwatch { number: of } if *of == number))
        );
        let main = runtime.state.main().expect("the main screen");
        assert!(!main.is_forwarding(port));
    }
    // And can be made again.
    open_palette(&mut runtime);
    pick(&mut runtime, "Forwarded ports");
    pick(&mut runtime, "Forward localhost:3000");
    assert_eq!(
        forwards(&runtime).last().expect("a forward").1,
        Forward::Port(3000)
    );
    assert!(
        runtime
            .state
            .main()
            .expect("the main screen")
            .is_forwarding(3000)
    );
}

/// Says these are the thread's servers now, as the stream of them does.
fn servers_now(runtime: &mut Runtime<App>, ports: &[u16]) {
    // The newest: the list is followed anew once something shows it again.
    let followed = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow }
                if follow.method == "subscribeDiscoveredLocalServers" =>
            {
                Some(*number)
            }
            _ => None,
        });
    let number = followed.expect("the servers followed");
    let server = |port: &u16| {
        json!({"host": "localhost", "port": port, "url": format!("http://localhost:{port}/"),
            "processName": "node", "pid": 4000, "terminal": null, "agent": {"threadId": "t1"}})
    };
    let servers: Vec<Value> = ports.iter().map(server).collect();
    let news = News::Values(vec![json!({ "servers": servers })]);
    hear(runtime, Event::Streamed { number, news });
}

#[test]
fn a_port_that_appears_does_not_take_the_palettes_press() {
    let mut runtime = scene("details-servers");
    open_palette(&mut runtime);
    pick(&mut runtime, "Forwarded ports");
    // The first row, "Forward localhost:3000", is lit; a lower port appears above it.
    servers_now(&mut runtime, &[2000, 3000]);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let asked = forwards(&runtime).last().map(|(_, forward)| *forward);
    assert_eq!(asked, Some(Forward::Port(3000)));
}

#[test]
fn the_row_that_asks_for_a_port_keeps_the_list_open() {
    let mut runtime = scene("details-servers");
    open_palette(&mut runtime);
    pick(&mut runtime, "Forwarded ports");
    servers_now(&mut runtime, &[]);
    pick(&mut runtime, "Type a port number to forward it");
    assert!(has(&runtime, "Type a port number to forward it"));
    let asked = forwards(&runtime);
    assert_eq!(asked.len(), 1, "only whose machine it is: {asked:?}");
}

/// Until nothing, or something, listens on a port of this machine.
fn until_listening(runtime: &mut Runtime<App>, port: u16, wanted: bool) {
    until(runtime, "the listener", |_| {
        TcpStream::connect(("127.0.0.1", port)).is_ok() == wanted
    });
}

/// A forward of the app's own, without the question whose machine the test's server is on.
fn forwarded_port(runtime: &mut Runtime<App>) -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|free| free.local_addr())
        .expect("a port")
        .port();
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .act(Action::Forward {
                number: WATCHES + 999,
                forward: Forward::Unprobed(port),
            });
    });
    until_listening(runtime, port, true);
    port
}

#[test]
fn a_forward_ends_when_its_server_is_removed_and_when_the_app_quits() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, first, second) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let first = server.new_pairing_url(&session).await;
        let second = server.new_pairing_url(&session).await;
        (server, session, first, second)
    });
    let paired = |link: &str| {
        let store = Store::in_home(&home.path().join("home"));
        let host = host_with(store, now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime.click("link");
        enter(&mut runtime, link);
        until(&mut runtime, "the server", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| matches!(main.view.connection, State::Connected { .. }))
        });
        runtime
    };

    let mut runtime = paired(&first);
    let port = forwarded_port(&mut runtime);
    runtime.update(|app, tx| app.remove_machine(&session.environment_id, tx));
    until_listening(&mut runtime, port, false);
    drop(runtime);

    let mut runtime = paired(&second);
    let port = forwarded_port(&mut runtime);
    drop(runtime);
    let start = std::time::Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(start.elapsed() < PATIENCE, "it still listens");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    tokio.block_on(server.kill());
}

#[test]
fn a_put_aside_servers_forward_is_listed_and_stopped_from_the_palette() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let serve = |home: &Home| {
        tokio.block_on(async {
            let server = Talia::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            let link = server.new_pairing_url(&session).await;
            (server, session.environment_id.clone(), link)
        })
    };
    let (a, id_a, link_a) = serve(&first);
    let (b, id_b, link_b) = serve(&second);
    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let shown = |runtime: &mut Runtime<App>, id: &str| {
        until(runtime, "the server", |runtime| {
            let current = runtime.state.machines.current.as_deref();
            let main = runtime.state.main();
            current == Some(id)
                && main.is_some_and(|main| matches!(main.view.connection, State::Connected { .. }))
        });
    };
    runtime.click("link");
    enter(&mut runtime, &link_a);
    shown(&mut runtime, &id_a);
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|free| free.local_addr())
        .expect("a port")
        .port();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.forward_by(port, None, Forward::Unprobed(port));
    });
    until(&mut runtime, "the forward", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.forwarded_to(port).is_some())
    });
    let main = runtime.state.main().expect("the main screen");
    let local = main.forwarded_to(port).expect("a forward");

    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link_b);
    shown(&mut runtime, &id_b);
    assert!(runtime.state.machines.parked(&id_a).is_some());
    settle(&mut runtime);
    until_listening(&mut runtime, local, true);

    open_palette(&mut runtime);
    pick(&mut runtime, "Forwarded ports");
    pick(&mut runtime, &format!("localhost:{local}"));
    pick(&mut runtime, "Stop forwarding");
    until_listening(&mut runtime, local, false);
    let parked = runtime.state.machines.parked(&id_a).expect("still beside");
    assert_eq!(parked.forwarded_to(port), None);
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Where the element keyed so is drawn.
fn drawn_at(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let ends = format!("/{key}");
    let found = runtime.elements().into_iter().find(|element| {
        let own = element.key.as_deref();
        own.is_some_and(|own| own == key || own.ends_with(&ends))
    });
    found.unwrap_or_else(|| panic!("{key} is drawn")).rect
}

/// Right-clicks the card, which opens the menu of its parts.
fn card_menu(runtime: &mut Runtime<App>) {
    let [x, y, w, _] = drawn_at(runtime, "details");
    runtime.secondary_down(x + w / 2.0, y + 20.0);
    runtime.secondary_up(x + w / 2.0, y + 20.0);
    settle(runtime);
}

#[test]
fn the_menu_chooses_what_the_card_shows_and_puts_it_back() {
    let mut runtime = scene("details-servers");
    card_menu(&mut runtime);
    assert!(runtime.find("card-item-servers").is_some());
    press(&mut runtime, "card-item-servers");
    assert!(
        !has(&runtime, "Servers, 5 running"),
        "{:?}",
        names(&runtime)
    );
    // The menu stays open for the next choice.
    press(&mut runtime, "card-item-gitActions");
    let main = runtime.state.main().expect("the main screen");
    assert!(main.card_shows("gitActions"));
    press(&mut runtime, "card-items-reset");
    servers_now(&mut runtime, &[3000]);
    assert!(has(&runtime, "Servers, 1 running"), "{:?}", names(&runtime));
    assert!(runtime.find("card-item-servers").is_none(), "it closed");
    let main = runtime.state.main().expect("the main screen");
    assert!(!main.card_shows("gitActions"));
}

#[test]
fn a_card_with_nothing_on_it_offers_to_choose() {
    let mut runtime = scene("details-servers");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for (id, _, _) in main.details_items() {
            main.show_on_card(id, false);
        }
    });
    settle(&mut runtime);
    press(&mut runtime, "card-choose");
    press(&mut runtime, "card-item-servers");
    servers_now(&mut runtime, &[3000]);
    assert!(has(&runtime, "Servers, 1 running"), "{:?}", names(&runtime));
}

/// The top and the bottom of what is keyed so.
fn span(runtime: &Runtime<App>, key: &str) -> (f32, f32) {
    let [_, top, _, height] = drawn_at(runtime, key);
    (top, top + height)
}

/// The room between two blocks, the lower edge of the first to the upper of the second.
fn between(runtime: &Runtime<App>, one: &str, next: &str) -> f32 {
    span(runtime, next).0 - span(runtime, one).1
}

/// Where the element at the end of this path is drawn.
fn at(runtime: &Runtime<App>, path: &str) -> [f32; 4] {
    let ends = format!("/{path}");
    let elements = runtime.elements().into_iter();
    let mut found = elements.filter(|element| element.path.ends_with(&ends));
    found
        .next()
        .unwrap_or_else(|| panic!("{path} is drawn"))
        .rect
}

#[test]
fn the_card_is_one_surface_with_rows_of_28_grouped_by_kind() {
    let runtime = scene("details-calm");
    let [x, _, width, _] = drawn_at(&runtime, "card-surface");
    assert_eq!(width, 280.0);
    for block in [
        "environment",
        "workspace",
        "branch",
        "git",
        "scripts",
        "context",
    ] {
        let [left, _, wide, high] = drawn_at(&runtime, &format!("block-{block}"));
        assert_eq!((left, wide, high), (x, 280.0, 28.0), "{block}");
    }
    // A row is 7 in from each edge.
    let [left, _, wide, _] = drawn_at(&runtime, "changes");
    assert_eq!((left, wide), (x + 7.0, 266.0));
    // Neighbours of one kind stand without room between them, meters 2 apart; a group of another
    // kind comes after 5, a line and 5.
    for (one, next) in [
        ("workspace", "branch"),
        ("branch", "git"),
        ("git", "scripts"),
    ] {
        let room = between(&runtime, &format!("block-{one}"), &format!("block-{next}"));
        assert_eq!(room, 0.0, "{one} and {next}");
    }
    assert_eq!(between(&runtime, "block-usage", "block-context"), 2.0);
    for (one, next) in [("environment", "workspace"), ("scripts", "usage")] {
        let room = between(&runtime, &format!("block-{one}"), &format!("block-{next}"));
        assert!((10.0..=11.0).contains(&room), "{one} and {next}: {room}");
    }
    let bottom = span(&runtime, "card-surface").1;
    assert!((bottom - span(&runtime, "block-context").1 - 5.0).abs() <= 1.0);
    // The grip stands beside its row, not over the row's sign.
    let [grip_x, _, grip_w, _] = at(&runtime, "block-git/grip");
    assert!(grip_x + grip_w <= left);
}

#[test]
fn a_group_with_nothing_in_it_takes_no_room_and_draws_no_line() {
    let mut runtime = scene("details-calm");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("usage", false);
        main.show_on_card("context", false);
    });
    settle(&mut runtime);
    let bottom = span(&runtime, "card-surface").1;
    assert!((bottom - span(&runtime, "block-scripts").1 - 5.0).abs() <= 1.0);
}

#[test]
fn the_branch_and_changes_rows_stand_before_git_has_answered() {
    let mut runtime = scene("details-calm");
    let tops = |runtime: &Runtime<App>| {
        ["block-branch", "block-git", "block-scripts"].map(|key| span(runtime, key).0)
    };
    let answered = tops(&runtime);
    let full = runtime.state.main().expect("the main screen").view.clone();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.changes = None;
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        for row in &mut shell.threads {
            std::sync::Arc::make_mut(row).branch = None;
        }
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(has(&runtime, "Branch"), "{:?}", names(&runtime));
    assert!(has(&runtime, "Changes"), "{:?}", names(&runtime));
    assert_eq!(tops(&runtime), answered);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").show_at_once(full);
    });
    settle(&mut runtime);
    assert_eq!(tops(&runtime), answered);
    assert!(
        has(&runtime, "Branch: feat/fog-signal"),
        "{:?}",
        names(&runtime)
    );
}

/// A thread whose folder was seen before comes with the lines it had, and not without any until the
/// server has told them again.
#[test]
fn the_changed_lines_of_a_folder_stay_until_others_are_told() {
    let mut runtime = scene("details-calm");
    let lines = "Changes vs main: 42 additions, 7 deletions";
    assert!(has(&runtime, lines), "{:?}", names(&runtime));
    let told = |runtime: &mut Runtime<App>, change: fn(&mut View)| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            change(&mut view);
            main.show_at_once(view);
        });
        runtime.frame(FRAME);
    };
    told(&mut runtime, |view| view.changes = None);
    assert!(has(&runtime, lines), "{:?}", names(&runtime));
    // What is done about the changes waits for the server.
    let main = runtime.state.main().expect("the main screen");
    assert!(main.view.changes.is_none());
    // Another folder has none of them.
    told(&mut runtime, |view| {
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        for row in &mut shell.threads {
            std::sync::Arc::make_mut(row).cwd = "/work/elsewhere".into();
        }
    });
    assert!(has(&runtime, "Changes"), "{:?}", names(&runtime));
}

#[test]
fn a_sections_rows_stand_on_the_card_under_a_heading_of_28() {
    let runtime = scene("details-servers");
    let [x, ..] = drawn_at(&runtime, "card-surface");
    let [left, _, _, high] = at(&runtime, "section-heading");
    assert_eq!((left, high), (x + 4.0, 28.0));
    assert_eq!(at(&runtime, "section-body")[0], x + 4.0);
}

#[test]
fn a_moved_part_stands_where_it_was_put() {
    let mut runtime = scene("details-context");
    let top = |runtime: &Runtime<App>, key: &str| drawn_at(runtime, key)[1];
    assert!(top(&runtime, "context-parts") > top(&runtime, "block-workspace"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.move_card_block("context", "environment");
    });
    settle(&mut runtime);
    assert!(top(&runtime, "context-parts") < top(&runtime, "block-environment"));
}

#[test]
fn the_agents_tasks_show_the_step_under_way_and_all_of_them_when_asked() {
    let mut runtime = scene("details-tasks");
    let current = "Running: Paint the door";
    assert!(has(&runtime, current), "{:?}", names(&runtime));
    assert!(!has(&runtime, "Completed: Read the logbook, 42s"));
    press(&mut runtime, "tasks-all");
    for wanted in [
        "Collapse tasks, 1 of 3 completed",
        "Completed: Read the logbook, 42s",
        current,
        "Pending: Trim the wick",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    press(&mut runtime, "tasks-all");
    assert!(!has(&runtime, "Pending: Trim the wick"));
}

/// The blocks in their order.
fn order(runtime: &Runtime<App>) -> Vec<&'static str> {
    runtime.state.main().expect("the main screen").card_order()
}

#[test]
fn a_part_is_dragged_by_its_grip_to_another_place() {
    let mut runtime = scene("details-context");
    let (from_x, from_y) = runtime.find("block-context/grip").expect("the grip");
    let [_, top, _, _] = drawn_at(&runtime, "block-environment");
    runtime.pointer_down(from_x, from_y);
    runtime.pointer_move(from_x, from_y - 8.0);
    runtime.pointer_move(from_x, top + 5.0);
    settle(&mut runtime);
    assert!(drawn_at(&runtime, "drop-line")[1] <= top + 1.0);
    runtime.pointer_up(from_x, top + 5.0);
    settle(&mut runtime);
    assert_eq!(order(&runtime)[..2], ["context", "environment"]);
    assert!(drawn_at(&runtime, "context-parts")[1] < drawn_at(&runtime, "block-environment")[1]);
}

#[test]
fn a_part_is_dragged_over_the_context_window_onto_the_rows_above_it() {
    let mut runtime = scene("details-context");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.move_card_block("context", "workspace");
    });
    settle(&mut runtime);
    assert_eq!(
        order(&runtime)[..3],
        ["environment", "context", "workspace"]
    );
    let (from_x, from_y) = runtime.find("block-workspace/grip").expect("the grip");
    let [_, context, _, _] = drawn_at(&runtime, "context-parts");
    let [_, top, _, _] = drawn_at(&runtime, "block-environment");
    runtime.pointer_down(from_x, from_y);
    runtime.pointer_move(from_x, from_y - 8.0);
    runtime.pointer_move(from_x, context + 5.0);
    settle(&mut runtime);
    runtime.pointer_move(from_x, top + 5.0);
    settle(&mut runtime);
    assert!(drawn_at(&runtime, "drop-line")[1] <= top + 1.0);
    runtime.pointer_up(from_x, top + 5.0);
    settle(&mut runtime);
    assert_eq!(order(&runtime)[..2], ["workspace", "environment"]);
}

#[test]
fn a_part_is_moved_by_the_keys_and_put_back_by_escape() {
    let mut runtime = scene("details-context");
    let before = order(&runtime);
    let carried = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.card_carried()
    };
    // A press without a move puts the focus on the grip and moves nothing.
    press(&mut runtime, "block-workspace/grip");
    assert_eq!(order(&runtime), before);
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.key(KeyEvent::from(Key::Up));
    settle(&mut runtime);
    assert_eq!(carried(&runtime), Some(("workspace", "environment")));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(carried(&runtime), None);
    assert_eq!(order(&runtime), before);

    runtime.key(KeyEvent::from(Key::Text(" ".into())));
    runtime.key(KeyEvent::from(Key::Up));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(order(&runtime)[..2], ["workspace", "environment"]);
}

#[test]
fn the_load_is_asked_while_shown_and_goes_when_the_server_cannot_say_it() {
    const ASKED: &str = "server.getHostResources";
    let mut runtime = scene("details-load");
    for wanted in [
        "Machine load",
        "CPU: 42%",
        "Memory: 18.0 GB / 64.0 GB",
        "Disk: 300 GB of 400 GB used, 100 GB free",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    let asked = calls(&runtime, ASKED).len();
    let tick = |runtime: &mut Runtime<App>, now: i64| {
        let mut due = None;
        runtime.update(|app, _| {
            due = app.main_mut().expect("the main screen").load_tick(now);
        });
        settle(runtime);
        due
    };
    let due = tick(&mut runtime, NOW).expect("a next time");
    assert_eq!(tick(&mut runtime, due - 1), Some(due));
    assert_eq!(calls(&runtime, ASKED).len(), asked, "not before it is due");
    let next = tick(&mut runtime, due).expect("a next time");
    assert_eq!(next, due + 15_000);
    assert_eq!(calls(&runtime, ASKED).len(), asked + 1);
    tick(&mut runtime, next);
    assert_eq!(calls(&runtime, ASKED).len(), asked + 1, "one at a time");
    let number = calls(&runtime, ASKED)[asked].0;
    let refusal = Refusal {
        tag: "EnvironmentAuthorizationError".into(),
        text: "no answer".into(),
    };
    let answer = Err(refusal);
    hear(&mut runtime, Event::Answered { number, answer });
    assert!(!has(&runtime, "CPU: 42%"), "{:?}", names(&runtime));
    assert!(
        runtime
            .state
            .main()
            .expect("a screen")
            .notices_said()
            .is_empty()
    );

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("machineLoad", false);
    });
    assert_eq!(tick(&mut runtime, next + 15_000), None);
}

#[test]
fn a_real_servers_load_is_on_the_card_once_chosen() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (_server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the card", |runtime| {
        runtime.find("details").is_some()
            && runtime
                .state
                .main()
                .is_some_and(|main| main.thread_id().is_some())
    });
    card_menu(&mut runtime);
    press(&mut runtime, "card-item-machineLoad");
    until(&mut runtime, "the load", |runtime| {
        let names = names(runtime);
        ["CPU: ", "Memory: ", "Disk: "]
            .iter()
            .all(|wanted| names.iter().any(|one| one.starts_with(wanted)))
    });
}

/// The names that begin with `start`.
fn named(runtime: &Runtime<App>, start: &str) -> Vec<String> {
    let mut names = names(runtime);
    names.retain(|one| one.starts_with(start));
    names
}

#[test]
fn a_threads_automations_are_listed_run_and_paused_one_at_a_time() {
    let mut runtime = scene("details-automations");
    for wanted in [
        "Automations, 5, next in 20m",
        "Run Triage new issues now",
        "Pause Triage new issues",
        "Show 1 more",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    let edits = named(&runtime, "Edit ");
    let listed: Vec<String> = { edits.iter() }
        .filter_map(|one| Some(one.split_once(", ")?.0.to_owned()))
        .collect();
    let wanted = [
        "Edit Review the open changes",
        "Edit Triage new issues",
        "Edit Weekly digest",
        "Edit After a deploy",
    ];
    assert_eq!(listed, wanted);
    assert!(named(&runtime, "Edit Review")[0].ends_with("last run: Succeeded"));
    // A webhook is called, not run by hand.
    assert!(!has(&runtime, "Run After a deploy now"));

    press(&mut runtime, "automation:triage/automation-run");
    let asked = calls(&runtime, "scheduledTasks.runNow");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, json!({"id": "triage"}));
    runtime.click("automation:review/automation-enabled");
    settle(&mut runtime);
    let switches = |runtime: &Runtime<App>| calls(runtime, "scheduledTasks.setEnabled");
    assert!(switches(&runtime).is_empty(), "one change at a time");
    let refusal = Refusal {
        tag: "ScheduledTaskError".into(),
        text: "The task is gone.".into(),
    };
    let number = asked[0].0;
    let answer = Err(refusal);
    hear(&mut runtime, Event::Answered { number, answer });
    let said = runtime.state.main().expect("a screen").notices_said();
    assert_eq!(said[0].1, "Could not run automation");

    press(&mut runtime, "automation:review/automation-enabled");
    let asked = switches(&runtime);
    assert_eq!(asked[0].1, json!({"id": "review", "enabled": false}));

    press(&mut runtime, "automations-more");
    assert!(has(&runtime, "Resume Nightly test run"));
    assert!(has(&runtime, "Show less"));

    press(&mut runtime, "automation:review/automation-edit");
    let main = runtime.state.main().expect("a screen");
    assert_eq!(main.settings_page(), Some(Page::Scheduled));
}

#[test]
fn the_automations_are_followed_only_while_the_card_has_them() {
    const SUBSCRIBE: &str = "scheduledTasks.subscribe";
    let mut runtime = scene("details-automations");
    let followed = actions(&runtime).iter().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == SUBSCRIBE => Some(*number),
        _ => None,
    });
    let followed = followed.expect("the tasks followed");
    press(&mut runtime, "automations-manage");
    let main = runtime.state.main_mut().expect("a screen");
    assert_eq!(main.settings_page(), Some(Page::Scheduled));
    main.close_settings();
    main.show_on_card("automations", false);
    settle(&mut runtime);
    let gone = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unfollow { number } if *number == followed));
    assert!(gone);
    assert!(named(&runtime, "Automations").is_empty());
}

#[test]
fn a_real_servers_automation_is_on_the_card_and_paused_from_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (_server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let task = json!({
            "title": "Count the lamps", "prompt": "Count the lamps.", "enabled": true,
            "schedule": {"type": "fixed_time", "timeOfDay": "09:00"}, "projectId": PROJECT,
            "threadId": "one", "threadMode": "continue",
            "workspaceStrategy": {"type": "root"},
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
        });
        call(&session, "scheduledTasks.upsert", &task).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the automation", |runtime| {
        has(runtime, "Pause Count the lamps")
    });
    // Its switch takes a press once the session has said what it may do.
    until(&mut runtime, "the leave to change it", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(Main::may_operate)
    });
    runtime.frame(FRAME);
    let id = runtime.state.main().expect("a screen").automations()[0]
        .id
        .clone();
    press(&mut runtime, &format!("automation:{id}/automation-enabled"));
    until(&mut runtime, "the pause", |runtime| {
        has(runtime, "Resume Count the lamps")
    });
}

/// The follows of the status of `cwd`.
fn status_follows(runtime: &Runtime<App>, cwd: &str) -> Vec<u64> {
    let of = |action: &Action| match action {
        Action::Follow { number, follow }
            if follow.method == "subscribeVcsStatus" && follow.payload["cwd"] == cwd =>
        {
            Some(*number)
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(of).collect()
}

/// The folders that Git actions were started in.
fn ran_in(runtime: &Runtime<App>) -> Vec<String> {
    let of = |action: &Action| match action {
        Action::Follow { follow, .. } if follow.method == "git.runStackedAction" => {
            follow.payload["cwd"].as_str().map(str::to_owned)
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(of).collect()
}

#[test]
fn a_threads_repositories_are_listed_and_followed_while_drawn() {
    let mut runtime = scene("details-repositories");
    for wanted in [
        "api, feat/fog, #41, 12 additions, 3 deletions",
        "docs, Detached HEAD",
        "tools, Not a Git repository",
        "web, main, 4 additions, 0 deletions",
        "Show 1 more",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    assert!(!has(&runtime, "Repository zebra"));
    assert!(status_follows(&runtime, "/work/zebra").is_empty());
    // Without the Git actions on the card, a row has none to open.
    runtime.click("repository:|work|web/repository-head");
    settle(&mut runtime);
    assert!(runtime.find("git-menu").is_none());

    press(&mut runtime, "repositories-more");
    assert!(has(&runtime, "Repository zebra"), "{:?}", names(&runtime));
    assert_eq!(status_follows(&runtime, "/work/zebra").len(), 1);

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("repositories", false);
    });
    settle(&mut runtime);
    assert!(!has(&runtime, "Repository api"));
    let followed = status_follows(&runtime, "/work/api")[0];
    let gone = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unfollow { number } if *number == followed));
    assert!(gone);
}

#[test]
fn a_repositorys_git_action_runs_in_its_folder_and_says_which() {
    let mut runtime = scene("details-repositories");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("gitActions", true);
    });
    settle(&mut runtime);
    let api = "repository:|work|api/repository-head";
    let web = "repository:|work|web/repository-head";
    press(&mut runtime, api);
    let refreshed = calls(&runtime, "vcs.refreshStatus");
    assert_eq!(
        refreshed.last().expect("asked").1,
        json!({"cwd": "/work/api"})
    );
    press(&mut runtime, "git-push");
    assert_eq!(ran_in(&runtime), ["/work/api"]);

    // On the default branch it asks first, and says of which repository and branch.
    press(&mut runtime, web);
    press(&mut runtime, "git-commit-push");
    assert_eq!(ran_in(&runtime), ["/work/api"], "not before the answer");
    let main = runtime.state.main().expect("a screen");
    let question = main.commits.question.as_ref().expect("a question");
    let said = &question.words.description;
    assert!(said.starts_with("Repository web, branch main."), "{said}");
    press(&mut runtime, "question-continue");
    assert_eq!(ran_in(&runtime), ["/work/api", "/work/web"]);
}

#[test]
fn a_repository_is_added_by_hand_and_removed_from_the_thread() {
    let mut runtime = scene("details-repositories-add");
    // Neither what is listed already nor a folder without a history is offered.
    let offered: Vec<String> = { runtime.elements().into_iter() }
        .filter(|element| {
            element.path.contains("repositories-picker/") && element.role == "menuitem"
        })
        .filter_map(|element| element.accessible_name)
        .collect();
    assert_eq!(offered, ["lantern", "quay"]);
    let asked = calls(&runtime, "workspace.listFolders").len();
    press(&mut runtime, "add-repository:|work|lantern");
    assert!(runtime.find("repositories-picker").is_none());
    assert!(has(&runtime, "Repository lantern"), "{:?}", names(&runtime));
    assert_eq!(status_follows(&runtime, "/work/lantern").len(), 1);
    // Added ones come first, and are kept with the thread.
    let listed = runtime.state.main().expect("a screen").repositories();
    assert_eq!(listed[0].name, "lantern");
    // The keyboard goes on from the new row.
    let held = { runtime.elements().into_iter() }.find(|one| one.focused);
    let held = held.map(|one| one.path).unwrap_or_default();
    assert!(
        held.ends_with("repository:|work|lantern/repository-head"),
        "{held}"
    );

    // It has a list to remove it from, with or without the Git actions on the card.
    press(&mut runtime, "repository:|work|lantern/repository-head");
    assert!(runtime.find("git-menu").is_none());
    let before = actions(&runtime).len();
    press(
        &mut runtime,
        "repository:|work|lantern/repository-footer/repository-remove",
    );
    assert!(
        !has(&runtime, "Repository lantern"),
        "{:?}",
        names(&runtime)
    );
    // It only leaves the app's list: the server is asked to do nothing.
    let since = &actions(&runtime)[before..];
    assert!(
        since.iter().all(|one| !matches!(one, Action::Call { .. })),
        "{since:?}"
    );
    assert_eq!(calls(&runtime, "workspace.listFolders").len(), asked);
    // One that the thread changed cannot be removed.
    press(&mut runtime, "repository:|work|api/repository-head");
    assert!(!has(&runtime, "Remove from this thread"));

    // A thread that has changed none yet can add one all the same.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let thread = std::sync::Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
        std::sync::Arc::make_mut(&mut thread.rewind).scopes.clear();
    });
    settle(&mut runtime);
    assert!(!has(&runtime, "Repository api"));
    assert!(runtime.find("repositories-other").is_some());
}

/// The names that the list of repositories to add offers.
fn offered(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|element| {
            element.path.contains("repositories-picker/") && element.role == "menuitem"
        })
        .filter_map(|element| element.accessible_name)
        .collect()
}

#[test]
fn a_worktree_is_added_to_a_task_folder_once_and_never_removed() {
    let mut runtime = scene("details-repositories-task");
    let listed = |runtime: &Runtime<App>| -> Vec<(String, String)> {
        let main = runtime.state.main().expect("a screen");
        let all = main.repositories().into_iter();
        all.map(|one| (one.name, one.cwd)).collect()
    };
    let both = |names: [&str; 2]| -> Vec<(String, String)> {
        let of = |name: &str| (name.to_owned(), format!("/task/{name}"));
        names.into_iter().map(of).collect()
    };
    // The changed one first, and each is followed in its worktree, not in the project's folder.
    assert_eq!(listed(&runtime), both(["web", "api"]));
    assert_eq!(status_follows(&runtime, "/task/api").len(), 1);
    assert_eq!(offered(&runtime), ["lantern", "quay"]);

    let lantern = "add-repository:|work|lantern";
    press(&mut runtime, lantern);
    let asked = calls(&runtime, "workspace.addTaskFolderRepository");
    assert_eq!(asked.len(), 1);
    let thread = runtime.state.main().and_then(Main::thread_id);
    assert_eq!(
        asked[0].1,
        json!({"threadId": thread.expect("open"), "repositoryPath": "/work/lantern"})
    );
    // Until the answer the row says so, and opens nothing.
    assert!(has(&runtime, "Adding a worktree of lantern..."));
    press(&mut runtime, "repositories-other");
    assert!(runtime.find("repositories-picker").is_none());

    // A refusal is said in the server's words, and nothing is asked again.
    let answer = Err(Refusal {
        tag: "TaskFolderError".to_owned(),
        text: "lantern has no branch to start from".to_owned(),
    });
    let number = asked[0].0;
    hear(&mut runtime, Event::Answered { number, answer });
    assert!(
        has(&runtime, "Could not add lantern"),
        "{:?}",
        names(&runtime)
    );
    assert!(has(&runtime, "Other repositories..."));
    assert_eq!(
        calls(&runtime, "workspace.addTaskFolderRepository").len(),
        1
    );

    // A worktree cannot be taken out of the list.
    press(&mut runtime, "repository:|work|api/repository-head");
    assert!(!has(&runtime, "Remove from this thread"));

    press(&mut runtime, "repositories-other");
    let number = calls(&runtime, "workspace.listFolders")
        .last()
        .map(|one| one.0);
    let answer = Ok(json!({"folders": [
        {"name": "quay", "path": "/work/quay", "state": "git"}]}));
    let number = number.expect("asked for");
    hear(&mut runtime, Event::Answered { number, answer });
    press(&mut runtime, "add-repository:|work|quay");
    let asked = calls(&runtime, "workspace.addTaskFolderRepository");
    let worktree = |name: &str| {
        json!({"repositoryPath": format!("/work/{name}"),
            "worktreePath": format!("/task/{name}"), "name": name})
    };
    let answer = Ok(
        json!({"root": "/task", "projectRoot": "/work", "projectIsWorktree": false,
        "repositories": [worktree("api"), worktree("web"), worktree("quay")]}),
    );
    let number = asked.last().expect("asked").0;
    hear(&mut runtime, Event::Answered { number, answer });
    assert!(has(&runtime, "Repository quay"), "{:?}", names(&runtime));
    assert_eq!(listed(&runtime).len(), 3);
    assert_eq!(status_follows(&runtime, "/task/quay").len(), 1);
}

#[test]
fn a_real_servers_task_folder_gets_one_more_worktree() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let user = home.path().join("home");
    let folder = home.path().join("project");
    // One that lies outside the project's folder, which the server refuses to add.
    let outside = home.path().join("moor");
    std::fs::create_dir_all(&user).expect("the home");
    let identity = "[user]\n\tname = Keeper\n\temail = keeper@example.invalid\n";
    std::fs::write(user.join(".gitconfig"), identity).expect("who commits");
    let git = |directory: &std::path::Path, args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(directory)
            .env("HOME", &user)
            .output()
            .expect("git");
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    let start = |repository: &std::path::Path| {
        std::fs::create_dir_all(repository).expect("a repository's folder");
        git(repository, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(repository.join("lamp.txt"), "off\n").expect("a file");
        git(repository, &["add", "-A"]);
        git(repository, &["commit", "--quiet", "--message=start"]);
    };
    for repository in [folder.join("api"), folder.join("web"), outside.clone()] {
        start(&repository);
    }
    let tracked = |path: &std::path::Path, name: &str| json!({"path": path.display().to_string(), "name": name});
    let inside = |name: &str| tracked(&folder.join(name), name);
    let (_server, link, worktree) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        let project = json!({
            "type": "project.create", "commandId": "command-project",
            "projectId": PROJECT, "title": "Lighthouse",
            "workspaceRoot": folder.display().to_string(),
            "trackedFolders": [inside("api"), inside("web")],
        });
        call(&session, "projects.mutate", &project).await;
        let created = json!({"cwd": folder.display().to_string(), "refName": "main",
            "newRefName": "task-fog", "path": null});
        let created = ask(&session, "vcs.createWorktree", &created).await;
        let worktree = created["worktree"]["path"]
            .as_str()
            .expect("a path")
            .to_owned();
        let thread = json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": "command-one", "threadId": "one", "projectId": PROJECT,
            "title": "First thread",
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": "task-fog", "worktreePath": worktree,
        });
        call(&session, "orchestration.dispatchCommand", &thread).await;
        // What lies in the project's folder when a task folder is made is in it from the start:
        // this one comes afterwards.
        start(&folder.join("quay"));
        let more = json!({
            "type": "project.update", "commandId": "command-more", "projectId": PROJECT,
            "trackedFolders": [inside("api"), inside("web"), inside("quay"), tracked(&outside, "moor")],
        });
        call(&session, "projects.mutate", &more).await;
        let link = server.new_pairing_url(&session).await;
        (server, link, worktree)
    });
    let task = std::path::PathBuf::from(&worktree);
    assert!(task.starts_with(home.path()), "{worktree}");
    let store = Store::in_home(&user);
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread_row().is_some())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("repositories", true);
    });
    until(&mut runtime, "the task folder's repositories", |runtime| {
        has(runtime, "Repository api")
            && has(runtime, "Repository web")
            && runtime.find("repositories-other").is_some()
    });
    assert!(!has(&runtime, "Repository quay"));
    // Picks one of the list, and says whether it was in it.
    let pick = |runtime: &mut Runtime<App>, name: &str, path: &std::path::Path| {
        press(runtime, "repositories-other");
        until(runtime, "what can be added", |runtime| {
            offered(runtime).iter().any(|one| one == name)
        });
        // Drawn where it is pressed.
        runtime.frame(FRAME);
        let path = path.display().to_string().replace('/', "|");
        press(runtime, &format!("add-repository:{path}"));
    };
    // Refused in the server's words, and no worktree is made.
    pick(&mut runtime, "moor", &outside);
    until(&mut runtime, "the refusal", |runtime| {
        has(runtime, "Could not add moor") && has(runtime, "Other repositories...")
    });
    let shown = names(&runtime);
    assert!(
        shown
            .iter()
            .any(|one| one.contains("moor lies outside the folders")),
        "{shown:?}"
    );
    assert!(!has(&runtime, "Repository moor"));
    pick(&mut runtime, "quay", &folder.join("quay"));
    until(&mut runtime, "the new worktree", |runtime| {
        has(runtime, "Repository quay")
    });
    let listed = runtime.state.main().expect("a screen").repositories();
    let added = listed.iter().find(|one| one.name == "quay").expect("quay");
    let made = std::path::PathBuf::from(&added.cwd);
    assert!(
        made.starts_with(task.parent().expect("the task folder")),
        "{}",
        added.cwd
    );
    assert_eq!(
        std::fs::read_to_string(made.join("lamp.txt")).expect("checked out"),
        "off\n"
    );
    assert_eq!(
        git(&made, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "task-fog"
    );
    // The repository itself stays where it was.
    assert_eq!(
        git(&folder.join("quay"), &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
}

#[test]
fn a_real_servers_tracked_repository_is_committed_alone() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let user = home.path().join("home");
    let folder = home.path().join("project");
    std::fs::create_dir_all(&user).expect("the home");
    let identity = "[user]\n\tname = Keeper\n\temail = keeper@example.invalid\n";
    std::fs::write(user.join(".gitconfig"), identity).expect("who commits");
    let git = |repository: &str, args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(folder.join(repository))
            .env("HOME", &user)
            .output()
            .expect("git");
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    for name in ["api", "web"] {
        std::fs::create_dir_all(folder.join(name)).expect("a repository's folder");
        git(name, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(folder.join(name).join("lamp.txt"), "off\n").expect("a file");
        git(name, &["add", "-A"]);
        git(name, &["commit", "--quiet", "--message=start"]);
    }
    let (_server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        let tracked =
            |name: &str| json!({"path": folder.join(name).display().to_string(), "name": name});
        let project = json!({
            "type": "project.create", "commandId": "command-project",
            "projectId": PROJECT, "title": "Lighthouse",
            "workspaceRoot": folder.display().to_string(),
            "trackedFolders": [tracked("api"), tracked("web")],
        });
        call(&session, "projects.mutate", &project).await;
        server.create_thread(&session, "one", "First thread").await;
        let message = json!({
            "type": "message.dispatch", "commandId": "command-ask",
            "createdBy": "user", "creationSource": "web",
            "threadId": "one", "messageId": "command-ask",
            "text": "write api/lamp.txt", "attachments": [],
            "dispatchMode": {"type": "start_immediately"},
        });
        call(&session, "orchestration.dispatchCommand", &message).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&user);
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    // A turn that changes a repository puts it on the thread's list.
    until(&mut runtime, "the first repository", |runtime| {
        let main = runtime.state.main();
        has(runtime, "Repository api") && main.is_some_and(|main| !main.is_running())
    });
    runtime.click("message");
    enter(&mut runtime, "write web/lamp.txt");
    until(&mut runtime, "the second repository", |runtime| {
        has(runtime, "Repository web")
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("gitActions", true);
    });
    let listed = runtime.state.main().expect("a screen").repositories();
    let api = listed.iter().find(|one| one.name == "api").expect("api");
    let row = format!("repository:{}", api.path.replace('/', "|"));
    until(&mut runtime, "the change in it", |runtime| {
        let main = runtime.state.main();
        let status = main.and_then(|main| main.git_of(&api.cwd));
        status.is_some_and(|status| status.has_changes)
    });
    runtime.frame(FRAME);
    press(&mut runtime, &format!("{row}/repository-head"));
    press(&mut runtime, "git-commit");
    runtime.click("commit-message");
    for letter in "Light".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.frame(FRAME);
    press(&mut runtime, "commit-submit");
    until(&mut runtime, "the commit", |_| {
        git("api", &["log", "-1", "--format=%s"]) == "Light"
    });
    assert_eq!(git("web", &["log", "-1", "--format=%s"]), "start");
    assert!(!git("web", &["status", "--porcelain"]).is_empty());
}

#[test]
fn a_row_of_the_list_is_in_reach_beside_the_floating_card() {
    let mut runtime = scene("tools");
    runtime.click("changes");
    settle(&mut runtime);
    let open_card = |runtime: &mut Runtime<App>| {
        runtime.click("details-toggle");
        settle(runtime);
        assert!(runtime.find("details").is_some());
    };
    let row = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.path.ends_with("/card"));
        let [x, y, w, h] = found.expect("a row").rect;
        (x + w / 2.0, y + h / 2.0)
    };

    open_card(&mut runtime);
    let (x, y) = row(&runtime);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    let menu = { runtime.elements().into_iter() }.any(|one| one.role == "menuitem");
    assert!(menu, "the row's menu opened");
    assert!(runtime.find("details").is_none());

    let mut runtime = scene("tools");
    runtime.click("changes");
    settle(&mut runtime);
    open_card(&mut runtime);
    let (x, y) = row(&runtime);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert!(runtime.find("details").is_none());
}

#[test]
fn the_card_stays_above_a_terminal_and_opens_over_split_panes_and_a_narrow_window() {
    let there = |runtime: &Runtime<App>| runtime.find("details").is_some();
    let press_button = |runtime: &mut Runtime<App>| {
        runtime.click("details-toggle");
        settle(runtime);
    };

    // A terminal under the conversation, with the keyboard in it.
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_terminal();
    });
    settle(&mut runtime);
    assert_eq!(runtime.state.main().expect("main").panes().len(), 2);
    let [x, y, _, h] = drawn_at(&runtime, "details");
    let [field_x, field_y, field_w, field_h] = drawn_at(&runtime, "message");
    assert!(field_x + field_w <= x, "beside the conversation");
    assert!(y + h <= field_y + field_h + 60.0, "above the terminal");
    assert!(drawn_at(&runtime, "branch")[1] < field_y, "with the branch");
    press_button(&mut runtime);
    assert!(!there(&runtime));
    press_button(&mut runtime);
    assert!(there(&runtime));

    // A diff beside the conversation: the card opens over both, and a press beside it closes it.
    let mut runtime = scene("tools");
    runtime.click("changes");
    settle(&mut runtime);
    assert!(!there(&runtime));
    press_button(&mut runtime);
    assert!(there(&runtime));
    runtime.click("details-behind");
    settle(&mut runtime);
    assert!(!there(&runtime));
    press_button(&mut runtime);
    press_button(&mut runtime);
    assert!(!there(&runtime));

    // A narrow window.
    let mut runtime = crate::scene_in("tools", (1100.0, 800.0), || NOW);
    assert!(!there(&runtime));
    press_button(&mut runtime);
    assert!(there(&runtime));
    press_button(&mut runtime);
    assert!(!there(&runtime));
}

#[test]
fn a_card_over_the_window_opens_the_branches_once() {
    let mut runtime = crate::scene_in("tools", (1100.0, 800.0), || NOW);
    let lists = |runtime: &Runtime<App>| {
        let elements = runtime.elements().into_iter();
        let list = elements.filter(|one| one.path.ends_with("/branch:main"));
        list.map(|one| one.path).collect::<Vec<_>>()
    };
    // Without the card the list stands over the field.
    runtime.click("branch");
    settle(&mut runtime);
    assert_eq!(lists(&runtime).len(), 1, "{:?}", lists(&runtime));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    runtime.click("details-toggle");
    settle(&mut runtime);
    let row = { runtime.elements().into_iter() }
        .find(|one| one.path.contains("/details/") && one.path.ends_with("/branch"))
        .expect("the card's row");
    let [x, y, w, h] = row.rect;
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    let found = lists(&runtime);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("/details/"), "{found:?}");
}

/// A press on a place of the floating card that nothing takes is not one beside the card.
#[test]
fn a_press_on_an_empty_place_of_the_floating_card_keeps_it_open() {
    let mut runtime = crate::scene_in("tools", (1100.0, 800.0), || NOW);
    press(&mut runtime, "details-toggle");
    let [x, y, w, h] = drawn_at(&runtime, "details");
    let press_at = |runtime: &mut Runtime<App>, x: f32, y: f32| {
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    // Its padding under the last part, then the same by its sides.
    for (at_x, at_y) in [(x + w / 2.0, y + h - 2.0), (x + 2.0, y + h / 2.0)] {
        press_at(&mut runtime, at_x, at_y);
        assert!(runtime.find("details").is_some(), "closed at {at_x} {at_y}");
    }
    // Beside it, it still closes.
    press_at(&mut runtime, x - 20.0, y + h / 2.0);
    assert!(runtime.find("details").is_none());
}

/// The web's popover closes at any press outside it, and what was pressed acts too.
#[test]
fn a_press_in_the_list_beside_the_floating_card_closes_it() {
    let mut runtime = scene("tools");
    runtime.click("changes");
    settle(&mut runtime);
    let open_card = |runtime: &mut Runtime<App>| {
        runtime.click("details-toggle");
        settle(runtime);
        assert!(runtime.find("details").is_some());
    };

    // Where the list has nothing.
    open_card(&mut runtime);
    let list = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("thread-list"))
        .expect("the list");
    let [x, y, w, h] = list.rect;
    let (x, y) = (x + w / 2.0, y + h - 4.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert!(runtime.find("details").is_none(), "left over the list");

    // A button of it, which does its own too.
    open_card(&mut runtime);
    runtime.click("hide-sidebar");
    settle(&mut runtime);
    assert!(main_of(&runtime).sidebar_hidden, "the button did not act");
    runtime.click("show-sidebar");
    settle(&mut runtime);
    assert!(runtime.find("details").is_none(), "left over the button");
}

/// "Open thread details by default" turned off: the card is away until it is opened in a thread,
/// and what was chosen in one thread says nothing of another.
#[test]
fn the_card_starts_away_when_that_is_chosen() {
    let mut runtime = scene("details-servers");
    assert!(runtime.find("details").is_some());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("threadDetailsStartOpen", json!(false));
    });
    settle(&mut runtime);
    assert!(runtime.find("details").is_none());
    let open = |runtime: &mut Runtime<App>, thread: &'static str| {
        runtime.update(move |app, _| {
            app.main_mut().expect("the main screen").open_thread(thread);
        });
        settle(runtime);
    };
    runtime.update(|app, _| {
        assert!(app.main_mut().expect("the main screen").toggle_card());
    });
    settle(&mut runtime);
    assert!(runtime.find("details").is_some());
    open(&mut runtime, "t3");
    assert!(runtime.find("details").is_none());
    open(&mut runtime, "t1");
    assert!(runtime.find("details").is_some());
}

/// Before the first message the card says where the thread will work, and its rows choose it.
#[test]
fn the_card_stands_beside_a_new_thread() {
    let mut runtime = scene("new-thread");
    if runtime.find("card-workspace").is_none() {
        press(&mut runtime, "details-toggle");
    }
    let all = names(&runtime).join("\n");
    assert!(runtime.find("card-branch").is_some(), "{all}");
    // One machine: there is none to choose.
    assert!(runtime.find("card-machine").is_none(), "{all}");
    press(&mut runtime, "card-workspace");
    press(&mut runtime, "mode:Current checkout");
    let main = runtime.state.main().expect("the main screen");
    let draft = main.new_draft().expect("the new thread");
    assert_eq!(draft.mode(), talia_native_client::threads::Mode::Checkout);
}
