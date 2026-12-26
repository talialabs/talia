//! Talia Connect in the window: the services are a stand-in on this computer.

use std::cell::Cell;
use std::io::{Read as _, Write as _};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::connect::Who;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::connect::{Account, Place};
use tempfile::TempDir;

use crate::FRAME;
use crate::server::{now, until};

#[allow(dead_code, reason = "the library's own tests use the rest of it")]
#[path = "../../../client/src/connect/tests/stand_in.rs"]
mod stand_in;

use stand_in::StandIn;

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
