//! Talia Connect in the window: the services are a stand-in on this computer.

use std::cell::Cell;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::{Env, Key, KeyEvent, Runtime, TextEdit};
use talia_native::app::connect::Who;
use talia_native::app::settings::Page;
use talia_native::app::{App, closing};
use talia_native::web_engine::tab::Profile;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::browser::here::Own;
use talia_native_client::connect::{Account, Place};
use talia_native_client::connection::State as Connection;
use talia_native_client::ssh::Options;
use talia_native_client::unsent::{Message, Shelf, Unsent};
use talia_native_client::{Session, Store, Vault};
use tempfile::TempDir;
use tokio::sync::Semaphore;

use crate::FRAME;
use crate::server::{now, until};

#[allow(dead_code, reason = "the library's own tests use the rest of it")]
#[path = "../../../client/src/connect/tests/stand_in.rs"]
mod stand_in;

use stand_in::{MACHINE, StandIn};

mod another;
mod ways;

pub(crate) struct Stage {
    pub(crate) there: Arc<StandIn>,
    /// The dialog after a sign-in may open. Else it would lie over what a test looks at.
    pub(crate) sets_up: Cell<bool>,
    folder: TempDir,
    /// Where the tokens are, when not in the file.
    vault: Option<Arc<dyn Vault>>,
    /// The app's `ssh`, and whether no door can be opened for it.
    ssh: Option<(Options, bool)>,
    /// The services answer on it.
    threads: tokio::runtime::Runtime,
}

impl Stage {
    pub(crate) fn new() -> Self {
        let threads = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a thread");
        let there = threads.block_on(StandIn::start());
        there.now.store(now(), Ordering::SeqCst);
        // The app looks at the real time, and a proof is good for half a minute.
        let clock = Arc::clone(&there);
        threads.spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                clock.now.store(now(), Ordering::SeqCst);
            }
        });
        Self {
            there,
            sets_up: Cell::new(false),
            folder: tempfile::tempdir().expect("a folder"),
            vault: None,
            ssh: None,
            threads,
        }
    }

    fn store(&self) -> Store {
        let store = Store::new(self.folder.path().join("app"));
        match &self.vault {
            Some(vault) => store.kept_in(Arc::clone(vault)),
            None => store,
        }
    }

    /// The app as it starts.
    pub(crate) fn app(&self) -> Runtime<App> {
        let host = host_with(self.store(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        if let Some((options, no_door)) = &self.ssh {
            runtime.state.ssh.options = options.clone();
            runtime.state.ssh.no_door = *no_door;
        }
        self.give_account(&mut runtime);
        runtime
    }

    /// The account of whoever is signed in to the app of this store, which is nobody at first.
    pub(crate) fn account_in(&self, store: Store) -> Account {
        let place = Place::read(|name| self.there.variable(name)).expect("a place");
        Account::open_at(store, place, 0).expect("a thread")
    }

    pub(crate) fn give_account(&self, runtime: &mut Runtime<App>) {
        runtime.state.use_connect(self.account_in(self.store()));
        if !self.sets_up.get() {
            for user in ["user_1", "user_2"] {
                runtime.state.never_set_up(user);
            }
        }
        runtime.frame(FRAME);
    }

    /// The person says yes to the page that the app has opened.
    pub(crate) fn say_yes(&self, runtime: &mut Runtime<App>) {
        let page = the_page(runtime);
        self.say_yes_on(&page);
    }

    fn say_yes_on(&self, page: &str) {
        let back = self.there.came_back(page);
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

/// The one page that the app opens now.
fn the_page(runtime: &mut Runtime<App>) -> String {
    let pages = Cell::new(Vec::new());
    until_page(runtime, &pages);
    let mut pages = pages.into_inner();
    assert_eq!(pages.len(), 1, "one page: {pages:?}");
    pages.remove(0)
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

/// The window is closed, as on a Mac: that it is brought back is what a test can see of it.
#[test]
fn the_app_comes_forward_when_the_browser_is_done() {
    let stage = Stage::new();
    let mut runtime = stage.app();
    let opened = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&opened);
    runtime.update(move |app, _| {
        app.outlives_window(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
    });

    // Given up in the app itself: nothing has come back.
    let ended = ask(&mut runtime);
    until_page(&mut runtime, &Cell::default());
    runtime.update(closing::closed);
    assert!(runtime.state.is_window_closed());
    runtime.state.cancel_connect_sign_in();
    until(&mut runtime, "the end", |_| ended.get().is_some());
    assert_eq!(opened.load(Ordering::SeqCst), 0);

    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the end", |_| ended.get() == Some(true));
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    assert!(!runtime.state.is_window_closed());

    // Another look at the sign-in that is there does not bring it again.
    runtime.update(closing::closed);
    some_frames(&mut runtime);
    assert_eq!(opened.load(Ordering::SeqCst), 1);
}

#[test]
fn the_account_is_managed_in_the_browser() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    let main = runtime.state.main_mut().expect("the workshop's");
    main.open_settings(Page::Connect);
    until(&mut runtime, "the page", |runtime| {
        runtime.find("connect-manage").is_some()
    });
    drop(runtime.take_url_requests());
    runtime.click("connect-manage");
    runtime.frame(FRAME);
    let page = stage.there.variable("TALIA_CONNECT_PAGE_URL");
    let page = format!("{}/settings", page.expect("the page"));
    assert_eq!(runtime.take_url_requests(), [page]);
}

/// The row of the apps is there when the service knows them, and leads to the same page.
#[test]
fn a_lost_computer_is_signed_out_in_the_browser() {
    let mut runtime = crate::scene("connect-account");
    assert!(runtime.find("connect-apps").is_some());
    assert!(runtime.find("connect-app-unconfirmed").is_none());
    runtime.update(|app, _| app.knows_apps_scripted(None));
    crate::settle(&mut runtime);
    assert!(runtime.find("connect-apps").is_none());

    let runtime = crate::scene("connect-account-before");
    assert!(runtime.find("connect-app-unconfirmed").is_some());
}

fn rect_of(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

/// What a sign-out from another device means here is read to its end, also in a narrow window.
#[test]
fn why_this_computer_is_signed_out_is_not_cut_off() {
    let runtime = crate::scene_in("connect-account-ended", (400.0, 860.0), || scenes::NOW);
    let [left, top, wide, high] = rect_of(&runtime, "connect-offer");
    let [x, y, w, h] = rect_of(&runtime, "connect-here-why");
    assert!(
        x >= left && x + w <= left + wide,
        "it is wider than its card"
    );
    assert!(y >= top && y + h <= top + high, "it runs out of its card");
    assert!(left + wide <= 400.0 && top + high <= 860.0);
    // Three lines at least: it wraps.
    assert!(h > 36.0, "{h}");
}

/// In a low window, with the list as a page of its own and beside a page.
#[test]
fn the_sign_in_stays_in_sight_below_the_settings_list() {
    for (scene, row) in [
        ("connect-settings", "nav-connect-sign-in"),
        ("connect-settings-in", "nav-talia-connect"),
    ] {
        for width in [700.0, 1800.0] {
            let height = 420.0;
            let mut runtime = crate::scene_in(scene, (width, height), || scenes::NOW);
            let before = rect_of(&runtime, row);
            assert!(
                before[1] + before[3] <= height,
                "{scene} {width}: {before:?}"
            );
            let [x, y, w, h] = rect_of(&runtime, "nav-general");
            runtime.wheel(x + w / 2.0, y + h / 2.0, -100_000.0);
            crate::settle(&mut runtime);
            assert!(rect_of(&runtime, "nav-general")[1] < y, "the list scrolls");
            assert_eq!(rect_of(&runtime, row), before, "{scene} {width}");
            // The last page of the list ends above it.
            let last = rect_of(&runtime, "nav-about");
            assert!(last[1] + last[3] <= before[1], "{scene} {width}: {last:?}");
        }
    }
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

pub(crate) fn signed_in(stage: &Stage) -> Runtime<App> {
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

/// After a sign-out the sign-in leaves the disk a moment later than the window. The app waits for
/// that when it quits; a test that drops it does not, and the next app would find somebody there.
fn until_forgotten(stage: &Stage, runtime: &mut Runtime<App>) {
    let file = stage.folder.path().join("app/connect.json");
    until(runtime, "the sign-in to leave the disk", |_| {
        let kept = std::fs::read_to_string(&file).unwrap_or_default();
        !kept.contains("\"signIn\"")
    });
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

/// Asks the account for its machines and waits for the answer to that. An answer to what was asked
/// before does not count, and nothing is asked in between: the app judges a list only while none is
/// being asked for. It has seen this one when this returns.
pub(crate) fn asks_again(runtime: &mut Runtime<App>) {
    let is_quiet = |runtime: &Runtime<App>| !runtime.state.asks_connect();
    until(runtime, "the answer to what was asked before", is_quiet);
    runtime.state.refresh_connect();
    until(runtime, "the answer", is_quiet);
    some_frames(runtime);
}

/// The same, and the account has said how the machine is.
fn heard_again(stage: &Stage, runtime: &mut Runtime<App>) {
    let path = format!("/v1/environments/{MACHINE}/status");
    let before = stage.there.count(&path);
    asks_again(runtime);
    assert!(stage.there.count(&path) > before, "it was not asked");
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
    assert_eq!(saved(&stage), [named]);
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
    until_forgotten(&stage, &mut runtime);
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

/// The account goes on having it. Its list does not switch it on, and a sign-in anew does: a machine
/// that is known over the account alone was forgotten with the sign-out, as upstream does it.
#[test]
fn a_machine_that_is_switched_off_stays_off_until_the_sign_out() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    runtime.update(|app, tx| app.press_switch(MACHINE, tx));
    let off = |runtime: &Runtime<App>| {
        runtime.state.is_switched_off(MACHINE) && runtime.state.machines.parked(MACHINE).is_none()
    };
    until(&mut runtime, "it is off", off);
    asks_again(&mut runtime);
    assert!(off(&runtime));
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "who it is", |runtime| {
        runtime.state.connect_who().is_some()
    });
    asks_again(&mut runtime);
    assert!(off(&runtime));
    assert_eq!(saved(&stage).len(), 2);

    runtime.update(|app, tx| app.press_switch("workshop", tx));
    until(&mut runtime, "the other one off", |runtime| {
        runtime.state.is_switched_off("workshop")
    });
    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none() && saved(&stage).len() == 1
    });
    until_forgotten(&stage, &mut runtime);
    drop(runtime);
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    // This one has a pairing of its own, and was never forgotten.
    assert!(runtime.state.is_switched_off("workshop"));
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
    // As many as the service says, not a number of the app's own.
    until(&mut runtime, "the number of tunnels", |runtime| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.text.as_deref() == Some("1 of 5 tunnels in use"))
    });
    let delete = format!("/v1/client/environment-links/{MACHINE}");
    // The second press of a double click does not take it out, and Return says no.
    runtime.click(&ask);
    runtime.frame(FRAME);
    runtime.click("connect-deregister-confirm");
    some_frames(&mut runtime);
    let has = crate::held_keys::has_the_keyboard;
    assert!(has(&runtime, "connect-deregister-cancel"));
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    assert!(runtime.find("connect-deregister-question").is_none());
    assert!(has(&runtime, &ask), "the keyboard goes back");
    assert_eq!(stage.there.count(&delete), 0);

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
    // It goes from this device too, and nothing is told of it twice.
    until(&mut runtime, "the one that was paired", |_| {
        saved(&stage) == [("workshop".to_owned(), "Workshop".to_owned())]
    });
    some_frames(&mut runtime);
    let said = format!("{:?}", runtime.elements());
    assert!(!said.contains("is gone from this device"), "{said}");
}

/// The person takes the machine out of the account on another device, and this app hears of it.
fn taken_out_elsewhere(stage: &Stage, runtime: &mut Runtime<App>) {
    stage.there.unlinked.store(true, Ordering::SeqCst);
    asks_again(runtime);
}

#[test]
fn a_machine_that_is_taken_out_on_another_device_goes_and_comes_back_with_its_drafts() {
    let stage = Stage::new();
    let draft = Unsent {
        thread: "thread-1".to_owned(),
        written: Message {
            text: "Half a message".to_owned(),
            ..Message::default()
        },
        ..Unsent::default()
    };
    let (mut shelf, _) = Shelf::open(&stage.store(), MACHINE);
    shelf.keep(&[draft]).expect("written");
    drop(shelf);
    let mut runtime = at_the_machine(&stage);
    keeps_pages(&stage);
    // The service fails: that says nothing about the machine.
    let list = "/v1/environments".to_owned();
    let fails = (500, serde_json::json!({}));
    let instead = || stage.there.instead.lock().expect("the answers");
    instead().insert(list.clone(), fails);
    taken_out_elsewhere(&stage, &mut runtime);
    asks_again(&mut runtime);
    assert_eq!(saved(&stage).len(), 1);

    instead().remove(&list);
    asks_again(&mut runtime);
    until(&mut runtime, "the end of it", |runtime| {
        runtime.state.main().is_none()
    });
    assert_eq!(saved(&stage), []);
    let said = runtime.state.machines.said().expect("it is told");
    assert!(said.contains("taken out of your Talia Connect"), "{said}");
    let (shelf, kept) = Shelf::open(&stage.store(), MACHINE);
    let words: Vec<_> = kept.iter().map(|one| one.written.text.as_str()).collect();
    assert_eq!(words, ["Half a message"]);
    drop(shelf);

    // Nothing that is here was deleted by what was done there.
    assert!(pages_are_kept(&stage));

    stage.there.unlinked.store(false, Ordering::SeqCst);
    asks_again(&mut runtime);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert_eq!(saved(&stage).len(), 1);
    assert!(pages_are_kept(&stage));
}

/// Where the pages of the machine keep what they do on this computer.
fn pages(stage: &Stage) -> PathBuf {
    let profiles = stage.store().browser_folder().join("profiles");
    Profile::folder_of(&profiles, MACHINE)
}

fn keeps_pages(stage: &Stage) {
    let own = Own {
        environment: MACHINE,
        epoch: "1",
        tab: "tab-1",
    };
    stage.store().keep_own_tab(own, true).expect("written");
    std::fs::create_dir_all(pages(stage)).expect("a folder");
    std::fs::write(pages(stage).join("cookies"), "made up").expect("written");
}

/// A question that was not answered is not there by itself when the machine is back in the list, or
/// the person signs in again.
#[test]
fn a_question_about_a_machine_goes_with_it_and_with_the_sign_in() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the machine", |_| saved(&stage).len() == 2);
    let main = runtime.state.main_mut().expect("the workshop's");
    main.open_settings(Page::Connect);
    let ask = format!("connect-deregister:{MACHINE}");
    let listed = |runtime: &mut Runtime<App>| {
        until(runtime, "the machine in the list", |runtime| {
            runtime.find(&ask).is_some()
        });
    };
    let asks = |runtime: &Runtime<App>| runtime.find("connect-deregister-question").is_some();
    listed(&mut runtime);
    runtime.click(&ask);
    some_frames(&mut runtime);
    assert!(asks(&runtime));
    taken_out_elsewhere(&stage, &mut runtime);
    until(&mut runtime, "the end of it", |runtime| {
        runtime.find(&ask).is_none()
    });
    stage.there.unlinked.store(false, Ordering::SeqCst);
    asks_again(&mut runtime);
    listed(&mut runtime);
    some_frames(&mut runtime);
    assert!(!asks(&runtime), "nobody asked for it");

    runtime.click(&ask);
    some_frames(&mut runtime);
    assert!(asks(&runtime));
    signed_out_elsewhere(&stage, &mut runtime);
    self::ask(&mut runtime);
    stage.say_yes(&mut runtime);
    listed(&mut runtime);
    some_frames(&mut runtime);
    assert!(!asks(&runtime), "nobody asked for it");
}

/// All of it or nothing.
fn pages_are_kept(stage: &Stage) -> bool {
    let tabs = !stage.store().own_tabs(MACHINE, "1").is_empty();
    assert_eq!(tabs, pages(stage).join("cookies").exists());
    tabs
}

#[test]
fn what_the_pages_of_a_machine_kept_that_was_taken_out_goes_with_the_sign_in() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    keeps_pages(&stage);
    taken_out_elsewhere(&stage, &mut runtime);
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
    some_frames(&mut runtime);
    assert!(pages_are_kept(&stage));

    // Also when the app was closed in between.
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "who it is", |runtime| {
        runtime.state.connect_who().is_some()
    });
    asks_again(&mut runtime);
    assert!(pages_are_kept(&stage));
    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the end of the pages", |_| {
        !pages(&stage).exists()
    });
    assert!(!pages_are_kept(&stage));
    until_forgotten(&stage, &mut runtime);
}

/// Another device links it again at that moment, or the first answer was of before.
#[test]
fn a_machine_that_is_back_in_the_second_list_does_not_go() {
    const LIST: &str = "/v1/environments";
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    let quiet = |runtime: &Runtime<App>| !runtime.state.asks_connect();
    until(&mut runtime, "the answer to what was asked before", quiet);
    let before = stage.there.count(LIST);
    // The first goes through, and the second waits.
    let one = Arc::new(Semaphore::new(1));
    { stage.there.held.lock().expect("what waits") }.insert(LIST.to_owned(), one);
    stage.there.unlinked.store(true, Ordering::SeqCst);
    runtime.state.refresh_connect();
    until(&mut runtime, "the second question", |_| {
        stage.there.count(LIST) == before + 2
    });
    assert_eq!(saved(&stage).len(), 1);
    stage.there.unlinked.store(false, Ordering::SeqCst);
    stage.there.lets_go(LIST);
    until(&mut runtime, "the answer", quiet);
    some_frames(&mut runtime);
    assert_eq!(saved(&stage).len(), 1);
    assert!(is_connected(&runtime, MACHINE));
}

/// The app does not use an address of another service. The machine is in the account all the same.
#[test]
fn a_machine_that_is_listed_with_an_address_that_is_not_used_does_not_go() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    let at = "http://machine.example.org/";
    let list = serde_json::json!({"environments": [{
        "environmentId": MACHINE, "label": "A machine", "linkedAt": "2026-12-26T10:00:00.000Z",
        "endpoint": {"httpBaseUrl": at, "wsBaseUrl": at, "providerKind": "cloudflare_tunnel"},
    }]});
    { stage.there.instead.lock().expect("the answers") }
        .insert("/v1/environments".to_owned(), (200, list));
    asks_again(&mut runtime);
    asks_again(&mut runtime);
    assert_eq!(saved(&stage).len(), 1);
}

/// It goes on without the account, so nothing is said of an end, whatever is on its screen.
#[test]
fn a_machine_that_was_paired_directly_too_stays_and_nothing_is_said() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    let [machine] = stage.store().machines().try_into().expect("one machine");
    let direct = serde_json::json!({ MACHINE: {"account": machine.origin, "ways": [{
        "origin": "http://192.168.1.20:3773", "link": "link-1", "token": "made-up",
        "expiresAt": now() + 86_400_000, "sure": true,
    }]}});
    let file = stage.folder.path().join("app/direct.json");
    std::fs::write(file, direct.to_string()).expect("written");
    write_on_an_issue(&mut runtime, "Half a comment");
    taken_out_elsewhere(&stage, &mut runtime);
    asks_again(&mut runtime);
    assert_eq!(saved(&stage).len(), 1);
    let main = runtime.state.main_mut().expect("its screen");
    let said = format!("{:?}", main.notices_said());
    assert!(!said.contains("not connected any more"), "{said}");
    assert!(!said.contains("is gone"), "{said}");
}

#[test]
fn a_machine_that_is_switched_off_is_told_when_it_goes_and_comes_back_switched_off() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    runtime.update(|app, tx| app.press_switch(MACHINE, tx));
    until(&mut runtime, "it is off", |runtime| {
        runtime.state.is_switched_off(MACHINE) && !is_connected(runtime, MACHINE)
    });
    taken_out_elsewhere(&stage, &mut runtime);
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
    some_frames(&mut runtime);
    let said = runtime.state.machines.said().expect("it is told");
    assert!(said.contains("taken out of your Talia Connect"), "{said}");
    stage.there.unlinked.store(false, Ordering::SeqCst);
    asks_again(&mut runtime);
    until(&mut runtime, "it is back", |_| saved(&stage).len() == 1);
    some_frames(&mut runtime);
    assert!(runtime.state.is_switched_off(MACHINE));
}

#[test]
fn a_machine_that_is_taken_out_stays_for_unsaved_work_and_is_not_asked_about_again_and_again() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    write_on_an_issue(&mut runtime, "Half a comment");
    taken_out_elsewhere(&stage, &mut runtime);
    asks_again(&mut runtime);
    let asked = stage.there.count("/v1/environments");
    some_frames(&mut runtime);
    some_frames(&mut runtime);
    assert_eq!(stage.there.count("/v1/environments"), asked);
    assert_eq!(saved(&stage).len(), 1);
    let words = written_on_an_issue(&runtime);
    assert_eq!(words.as_deref(), Some("Half a comment"));
    // It does not go under the hand that cuts the words out, but once it is left.
    write_on_an_issue(&mut runtime, "");
    some_frames(&mut runtime);
    assert!(runtime.state.main().is_some());
    runtime.state.add_machine();
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
}

#[test]
fn a_refused_deregister_gives_its_trace_id_to_copy() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the machine", |_| saved(&stage).len() == 2);
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    let main = runtime.state.main_mut().expect("the workshop's");
    main.open_settings(Page::Connect);
    let ask = format!("connect-deregister:{MACHINE}");
    until(&mut runtime, "the page", |runtime| {
        runtime.find(&ask).is_some()
    });
    let no = serde_json::json!({"_tag": "RelayInternalError", "code": "internal_error",
        "reason": "database_unavailable", "traceId": "trace-1"});
    let delete = format!("/v1/client/environment-links/{MACHINE}");
    let mut instead = stage.there.instead.lock().expect("the answers");
    instead.insert(delete, (500, no));
    drop(instead);
    runtime.click(&ask);
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-deregister-confirm");
    let copy = |runtime: &Runtime<App>| {
        let mut all = (1..9).map(|at| format!("notice-{at}/content/words/actions/action"));
        all.find(|key| runtime.find(key).is_some())
    };
    until(&mut runtime, "the refusal", |runtime| {
        copy(runtime).is_some()
    });
    let main = runtime.state.main_mut().expect("the workshop's");
    let said = main.notices_said().into_iter();
    let said: Vec<_> = said.map(|(_, title, words)| (title, words)).collect();
    let words = "Talia Connect is unavailable. Try again.".to_owned();
    let refused = ("Could not deregister server".to_owned(), Some(words));
    assert!(said.contains(&refused), "{said:?}");
    let mut all = runtime.elements().into_iter();
    assert!(all.any(|one| one.text.as_deref() == Some("Copy trace ID")));
    let copy = copy(&runtime).expect("the button");
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click(&copy);
    let copied = board.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some("trace-1"));
    // It is still of the account.
    assert!(runtime.find(&ask).is_some());
}

/// Another copy of the app signs out, and this one hears of it as it asks the service.
fn signed_out_elsewhere(stage: &Stage, runtime: &mut Runtime<App>) {
    std::fs::remove_file(stage.folder.path().join("app/connect.json")).expect("signed out");
    asks_again(runtime);
    until(runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none()
    });
    some_frames(runtime);
}

pub(crate) fn some_frames(runtime: &mut Runtime<App>) {
    for _ in 0..20 {
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Words on the screen of the shown machine that are kept nowhere else.
fn write_on_an_issue(runtime: &mut Runtime<App>, words: &str) {
    let main = runtime.state.main_mut().expect("its screen");
    main.write_comment("issue");
    main.issues.comment = TextEdit::new(words);
}

fn written_on_an_issue(runtime: &Runtime<App>) -> Option<String> {
    let main = runtime.state.main()?;
    Some(main.issues.comment.text.to_string())
}

/// The machine of the account, connected and shown.
pub(crate) fn at_the_machine(stage: &Stage) -> Runtime<App> {
    let mut runtime = signed_in(stage);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert_eq!(runtime.state.machines.current.as_deref(), Some(MACHINE));
    runtime
}

#[test]
fn a_draft_is_still_there_after_signing_out() {
    let stage = Stage::new();
    let draft = Unsent {
        thread: "thread-1".to_owned(),
        written: Message {
            text: "Half a message".to_owned(),
            ..Message::default()
        },
        ..Unsent::default()
    };
    let (mut shelf, _) = Shelf::open(&stage.store(), MACHINE);
    shelf.keep(&[draft]).expect("written");
    drop(shelf);
    let mut runtime = at_the_machine(&stage);
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Connect);
    until(&mut runtime, "the button", |runtime| {
        runtime.find("connect-sign-out").is_some()
    });
    runtime.click("connect-sign-out");
    until(&mut runtime, "the end of it", |runtime| {
        runtime.state.main().is_none()
    });
    assert_eq!(saved(&stage), []);
    let (_, kept) = Shelf::open(&stage.store(), MACHINE);
    let words: Vec<_> = kept.iter().map(|one| one.written.text.as_str()).collect();
    assert_eq!(words, ["Half a message"]);
}

#[test]
fn signing_out_asks_when_something_would_be_lost() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    write_on_an_issue(&mut runtime, "Half a comment");
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Connect);
    let (ask, confirm) = ("connect-sign-out", "connect-sign-out-confirm");
    until(&mut runtime, "the button", |runtime| {
        runtime.find(ask).is_some()
    });
    runtime.click(ask);
    runtime.frame(FRAME);
    runtime.click(confirm);
    some_frames(&mut runtime);
    assert!(runtime.find(confirm).is_some(), "a double click agreed");
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-sign-out-cancel");
    some_frames(&mut runtime);
    assert!(runtime.find(confirm).is_none());
    assert!(runtime.state.connect_who().is_some());

    runtime.click(ask);
    crate::double_press::wait(&mut runtime, 0.6);
    // There is more to lose by now than the question said.
    let main = runtime.state.main_mut().expect("its screen");
    main.write_comment("another issue");
    main.issues.comment = TextEdit::new("One more");
    runtime.click(confirm);
    some_frames(&mut runtime);
    assert!(runtime.state.connect_who().is_some(), "it is asked again");
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click(confirm);
    until(&mut runtime, "the end of it", |runtime| {
        runtime.state.main().is_none()
    });
    assert_eq!(saved(&stage), []);
}

#[test]
fn a_sign_in_that_ends_by_itself_leaves_the_screen_with_unsaved_work() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    write_on_an_issue(&mut runtime, "Half a comment");
    signed_out_elsewhere(&stage, &mut runtime);
    assert_eq!(saved(&stage).len(), 1);
    assert!(!is_connected(&runtime, MACHINE));
    let words = written_on_an_issue(&runtime);
    assert_eq!(words.as_deref(), Some("Half a comment"));

    // Signed in again the work goes on where it was.
    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert_eq!(ended.get(), Some(true));
    assert_eq!(saved(&stage).len(), 1);
    let main = runtime.state.main_mut().expect("its screen");
    main.write_comment("issue");
    let words = written_on_an_issue(&runtime);
    assert_eq!(words.as_deref(), Some("Half a comment"));

    // It does not go under the hand that cuts the words out, but once it is left.
    signed_out_elsewhere(&stage, &mut runtime);
    write_on_an_issue(&mut runtime, "");
    some_frames(&mut runtime);
    assert!(runtime.state.main().is_some());
    runtime.state.add_machine();
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
    assert!(runtime.state.machines.parked(MACHINE).is_none());
}

/// What a quit asks about, the end of a sign-in does not take either.
#[test]
fn an_unsaved_definition_is_asked_about_at_the_sign_out_and_outlives_an_end_by_itself() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    let main = runtime.state.main_mut().expect("its screen");
    // A new file, which exists once it is saved.
    main.open_definition("ship.ts");
    assert!(main.definition_dirty());
    main.open_settings(Page::Connect);
    until(&mut runtime, "the button", |runtime| {
        runtime.find("connect-sign-out").is_some()
    });
    runtime.click("connect-sign-out");
    crate::double_press::wait(&mut runtime, 0.6);
    assert!(runtime.find("connect-sign-out-confirm").is_some());
    let said = format!("{:?}", runtime.elements());
    assert!(said.contains("ship.ts"), "{said}");
    // It is read aloud with the question too, which ends in "lost:" otherwise.
    let nodes = runtime.accessibility_tree().nodes;
    let mut nodes = nodes.iter().map(|(_, node)| node);
    let question = nodes.find(|node| node.label() == Some("Sign out of Talia Connect?"));
    let aloud = question.and_then(|node| node.description().map(str::to_owned));
    let aloud = aloud.unwrap_or_default();
    assert!(aloud.contains("and lost: "), "{aloud}");
    assert!(aloud.contains("ship.ts"), "{aloud}");
    runtime.click("connect-sign-out-cancel");
    some_frames(&mut runtime);
    assert!(runtime.state.connect_who().is_some());

    signed_out_elsewhere(&stage, &mut runtime);
    assert_eq!(saved(&stage).len(), 1);
    let kept = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.is_some_and(talia_native::app::Main::definition_dirty)
    };
    assert!(kept(&runtime));

    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert_eq!(ended.get(), Some(true));
    assert!(kept(&runtime));
}

#[test]
fn a_sign_in_that_cannot_be_read_removes_nothing() {
    let stage = Stage::new();
    drop(at_the_machine(&stage));
    let file = stage.folder.path().join("app/connect.json");
    let good = std::fs::read(&file).expect("the sign-in");
    std::fs::write(&file, "{ no").expect("damaged");
    let mut runtime = stage.app();
    // The machine is seen, and says why it is not connected.
    until(&mut runtime, "its reason", |runtime| {
        runtime.state.main().is_some_and(|main| {
            matches!(&main.view.connection, Connection::Waiting { reason, .. }
                if reason.words.contains("sign-in could not be read"))
        })
    });
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Environments);
    // It was read by then, and nobody is signed in.
    until(&mut runtime, "the offer", |runtime| {
        runtime.find("connect-sign-in-here").is_some()
    });
    some_frames(&mut runtime);
    assert_eq!(saved(&stage).len(), 1);
    assert!(runtime.state.main().is_some());

    // Once it can be read it goes on by itself.
    std::fs::write(&file, good).expect("whole again");
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert!(runtime.state.connect_who().is_some());
}

/// Two copies of the app run, and what this one knows of the saved servers is of before.
#[test]
fn a_server_that_another_copy_paired_meanwhile_stays_as_it_is() {
    let origin = |stage: &Stage| stage.store().machines()[0].origin.clone();
    // Before its machine comes from the account.
    let stage = Stage::new();
    let mut runtime = stage.app();
    paired(&stage, MACHINE);
    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the end", |_| ended.get() == Some(true));
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.machines.parked(MACHINE).is_some() || runtime.state.main().is_some()
    });
    assert_eq!(origin(&stage), "http://127.0.0.1:1");

    // And before the sign-in is over.
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    paired(&stage, MACHINE);
    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none()
    });
    some_frames(&mut runtime);
    assert_eq!(origin(&stage), "http://127.0.0.1:1");
    assert_eq!(runtime.state.machines.known[0].origin, "http://127.0.0.1:1");
    let main = runtime.state.main().expect("it is reached the other way");
    assert_eq!(main.origin, "http://127.0.0.1:1");
}

#[test]
fn a_copy_that_is_signed_out_leaves_the_machines_of_another_alone() {
    let stage = Stage::new();
    let mut out = stage.app();
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the machine", |_| saved(&stage).len() == 1);
    // It reads the saved servers anew.
    out.state.add_machine();
    assert_eq!(out.state.machines.known.len(), 1);
    some_frames(&mut out);
    assert_eq!(saved(&stage).len(), 1);
}
