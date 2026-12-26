//! Talia Connect in the window: the services are a stand-in on this computer.

use std::cell::Cell;
use std::io::{Read as _, Write as _};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::connect::Who;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with};
use talia_native_client::connect::{Account, Place};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Session, Store};
use tempfile::TempDir;

use crate::FRAME;
use crate::server::{now, until};

#[allow(dead_code, reason = "the library's own tests use the rest of it")]
#[path = "../../../client/src/connect/tests/stand_in.rs"]
mod stand_in;

use stand_in::{MACHINE, StandIn};

struct Stage {
    there: Arc<StandIn>,
    folder: TempDir,
    /// The services answer on it.
    threads: tokio::runtime::Runtime,
}

impl Stage {
    fn new() -> Self {
        let threads = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a thread");
        let there = threads.block_on(StandIn::start());
        there.now.store(now(), Ordering::SeqCst);
        Self {
            there,
            folder: tempfile::tempdir().expect("a folder"),
            threads,
        }
    }

    fn store(&self) -> Store {
        Store::new(self.folder.path().join("app"))
    }

    /// The app as it starts.
    fn app(&self) -> Runtime<App> {
        let host = host_with(self.store(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        let place = Place::read(|name| self.there.variable(name)).expect("a place");
        let account = Account::open_at(self.store(), place, 0).expect("a thread");
        runtime.state.use_connect(account);
        runtime.frame(FRAME);
        runtime
    }

    /// The person says yes to the page that the app has opened.
    fn say_yes(&self, runtime: &mut Runtime<App>) {
        let pages = Cell::new(Vec::new());
        until_page(runtime, &pages);
        let pages = pages.into_inner();
        assert_eq!(pages.len(), 1, "one page: {pages:?}");
        let back = self.there.came_back(&pages[0]);
        let (_, back) = back.split_once("://").expect("an address");
        let (host, path) = back.split_once('/').expect("a path");
        let mut stream = std::net::TcpStream::connect(host).expect("the app");
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )
        .expect("sent");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("an answer");
        assert!(answer.contains("200 OK"), "{answer}");
    }
}

fn until_page(runtime: &mut Runtime<App>, pages: &Cell<Vec<String>>) {
    let end = std::time::Instant::now() + talia_native_testing::PATIENCE;
    loop {
        runtime.frame(FRAME);
        let asked = runtime.take_url_requests();
        if !asked.is_empty() {
            return pages.set(asked);
        }
        assert!(std::time::Instant::now() < end, "no page was opened");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Asks for the sign-in, and keeps what came of it.
fn ask(runtime: &mut Runtime<App>) -> Rc<Cell<Option<bool>>> {
    let ended = Rc::new(Cell::new(None));
    let told = Rc::clone(&ended);
    runtime.state.sign_in_to_connect(move |app, signed_in, _| {
        assert_eq!(told.replace(Some(signed_in)), None, "it is told once");
        assert_eq!(app.connect_who().is_some(), signed_in);
    });
    ended
}

#[test]
fn whoever_asks_for_the_sign_in_hears_how_it_ended() {
    let stage = Stage::new();
    let mut runtime = stage.app();
    assert_eq!(runtime.state.connect_who(), None);

    // Given up.
    let ended = ask(&mut runtime);
    until_page(&mut runtime, &Cell::default());
    assert_eq!(ended.get(), None);
    runtime.state.cancel_connect_sign_in();
    until(&mut runtime, "the end", |_| ended.get().is_some());
    assert_eq!(ended.get(), Some(false));

    // Two ask at once: one page, and both hear.
    let (one, two) = (ask(&mut runtime), ask(&mut runtime));
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the end", |_| one.get().is_some());
    assert_eq!((one.get(), two.get()), (Some(true), Some(true)));
    let who = Who {
        user: Some("user_1".to_owned()),
        identity: Some("user_1@example.org".to_owned()),
    };
    assert_eq!(runtime.state.connect_who(), Some(who.clone()));

    // Somebody is: no other page.
    let again = ask(&mut runtime);
    runtime.frame(FRAME);
    assert_eq!(again.get(), Some(true));
    assert_eq!(runtime.take_url_requests(), Vec::<String>::new());

    // Also after another start, where it is asked before the files are read.
    drop(runtime);
    let mut runtime = stage.app();
    let again = ask(&mut runtime);
    until(&mut runtime, "the end", |_| again.get().is_some());
    assert_eq!(again.get(), Some(true));
    assert_eq!(runtime.state.connect_who(), Some(who));

    runtime.state.sign_out_of_connect();
    runtime.frame(FRAME);
    assert_eq!(runtime.state.connect_who(), None);
    drop(stage.threads);
}

/// A picture and an app whose service is set up wrongly.
#[test]
fn without_an_account_a_sign_in_ends_at_once() {
    let folder = tempfile::tempdir().expect("a folder");
    let host = host_with(Store::new(folder.path().join("app")), now);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let ended = ask(&mut runtime);
    runtime.frame(FRAME);
    assert_eq!(ended.get(), Some(false));
}

fn signed_in(stage: &Stage) -> Runtime<App> {
    let mut runtime = stage.app();
    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the end", |_| ended.get() == Some(true));
    runtime
}

/// A server that was paired, where nothing answers.
fn paired(stage: &Stage, id: &str) {
    let session = Session {
        origin: "http://127.0.0.1:1".to_owned(),
        environment_id: id.to_owned(),
        label: "Workshop".to_owned(),
        token: "made-up".into(),
    };
    stage.store().save(&session).expect("saved");
}

fn saved(stage: &Stage) -> Vec<(String, String)> {
    let machines = stage.store().machines().into_iter();
    machines
        .map(|one| (one.environment_id, one.label))
        .collect()
}

fn is_connected(runtime: &Runtime<App>, id: &str) -> bool {
    let app = &runtime.state;
    let main = if app.machines.current.as_deref() == Some(id) {
        app.main()
    } else {
        app.machines.parked(id)
    };
    main.is_some_and(|main| matches!(main.view.connection, Connection::Connected { .. }))
}

/// Asks the account once more and waits until it has said how the machine is.
fn heard_again(stage: &Stage, runtime: &mut Runtime<App>) {
    let path = format!("/v1/environments/{MACHINE}/status");
    let before = stage.there.count(&path);
    runtime.state.refresh_connect();
    until(runtime, "another answer", |_| {
        stage.there.count(&path) > before
    });
    for _ in 0..20 {
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn the_machines_of_the_account_come_connect_and_go_with_the_sign_in() {
    let stage = Stage::new();
    let mut runtime = signed_in(&stage);
    // There was no server: this one has the window.
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert_eq!(runtime.state.machines.current.as_deref(), Some(MACHINE));
    let named = (MACHINE.to_owned(), "Renamed".to_owned());
    assert_eq!(saved(&stage), [named.clone()]);
    let main = runtime.state.main().expect("its screen");
    assert_eq!(main.origin, stage.there.machine);

    // After another start it has the window again.
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.machines.current.as_deref() == Some(MACHINE)
    });
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });

    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the end of it", |runtime| {
        runtime.state.main().is_none()
    });
    assert_eq!(saved(&stage), []);
    assert!(runtime.state.machines.known.is_empty());

    // Another copy of the app signed out while this one was closed.
    drop(runtime);
    let runtime = signed_in(&stage);
    drop(runtime);
    paired(&stage, "workshop");
    let mut other = stage.app();
    until(&mut other, "both", |_| saved(&stage).len() == 2);
    drop(other);
    std::fs::remove_file(stage.folder.path().join("app/connect.json")).expect("signed out");
    let mut runtime = stage.app();
    until(&mut runtime, "the end of it", |_| saved(&stage).len() == 1);
    assert_eq!(saved(&stage)[0].0, "workshop");
}

#[test]
fn a_machine_that_was_removed_stays_away_until_it_is_added() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    // What is shown stays.
    assert_eq!(runtime.state.machines.current.as_deref(), Some("workshop"));

    runtime.update(|app, tx| app.remove_machine(MACHINE, tx));
    heard_again(&stage, &mut runtime);
    assert_eq!(saved(&stage).len(), 1);
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "who it is", |runtime| {
        runtime.state.connect_who().is_some()
    });
    heard_again(&stage, &mut runtime);
    assert_eq!(saved(&stage).len(), 1);

    let main = runtime.state.main_mut().expect("the workshop's");
    main.open_settings(Page::Environments);
    let add = format!("connect-add:{MACHINE}");
    until(&mut runtime, "the button", |runtime| {
        runtime.find(&add).is_some()
    });
    runtime.click(&add);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert!(runtime.find(&add).is_none());
    assert_eq!(saved(&stage).len(), 2);

    // Signed in anew the list of what was removed is a new one.
    runtime.update(|app, tx| app.remove_machine(MACHINE, tx));
    runtime.frame(FRAME);
    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none()
    });
    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the machine", |_| saved(&stage).len() == 2);
    assert_eq!(ended.get(), Some(true));
}

#[test]
fn a_machine_that_is_paired_stays_as_it_is() {
    let stage = Stage::new();
    paired(&stage, MACHINE);
    let mut runtime = signed_in(&stage);
    heard_again(&stage, &mut runtime);
    let known = &runtime.state.machines.known;
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].origin, "http://127.0.0.1:1");
    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none()
    });
    assert_eq!(saved(&stage).len(), 1, "it is not of the account");
}

#[test]
fn a_machine_is_taken_out_of_the_account_on_its_page() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the machine", |_| saved(&stage).len() == 2);
    let main = runtime.state.main_mut().expect("the workshop's");
    main.open_settings(Page::Connect);
    let ask = format!("connect-deregister:{MACHINE}");
    until(&mut runtime, "the page", |runtime| {
        runtime.find(&ask).is_some()
    });
    let delete = format!("/v1/client/environment-links/{MACHINE}");
    runtime.click(&ask);
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-deregister-cancel");
    runtime.frame(FRAME);
    assert_eq!(stage.there.count(&delete), 0);

    runtime.click(&ask);
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-deregister-confirm");
    until(&mut runtime, "the end", |runtime| {
        runtime.find("connect-nothing").is_some()
    });
    assert_eq!(stage.there.count(&delete), 1);
    // The saved server stays, as in the web app.
    assert_eq!(saved(&stage).len(), 2);
}
