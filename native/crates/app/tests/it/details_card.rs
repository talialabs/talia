//! The parts of the details card: dev servers, automations, tasks, repositories, load, context.

use std::io::{BufRead as _, BufReader};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::details_card::WATCHES;
use talia_native::app::{App, Server};
use talia_native::scenes::NOW;
use talia_native::{SIZE, host_with};
use talia_native_client::browser::stream::Seen;
use talia_native_client::connection::State;
use talia_native_client::details_card::forward::Forward;
use talia_native_client::{Action, Event, News, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server as Talia};

use crate::server::{now, until};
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
    // One at a time.
    runtime.click("server:Some(4102):localhost:5173/forward-server");
    settle(&mut runtime);
    assert_eq!(forwards(&runtime).len(), asked.len());

    told(&mut runtime, number, json!({"listening": 3001}));
    assert!(has(&runtime, "localhost:3000 Forwarded to :3001"));
    assert!(has(&runtime, "Stop forwarding localhost:3000"));
    press(&mut runtime, first);
    let stopped = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unwatch { number: one } if *one == number));
    assert!(stopped);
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
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let (mut listener, port) = Listener::start("one");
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
        // The panel takes the card's place.
        runtime.update(|app, _| app.main_mut().expect("a screen").toggle_panel());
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
    let names: Vec<String> = entries
        .map(talia_native::app::palette::Entry::name)
        .collect();
    let index = names.iter().position(|name| name == title);
    let index = index.unwrap_or_else(|| panic!("no {title}: {names:?}"));
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .palette_point(index);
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

/// Says these are the thread's servers now, as the stream of them does.
fn servers_now(runtime: &mut Runtime<App>, ports: &[u16]) {
    let followed = actions(runtime).iter().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "subscribeDiscoveredLocalServers" => {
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

    runtime.click("environments");
    runtime.click("add-environment");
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
