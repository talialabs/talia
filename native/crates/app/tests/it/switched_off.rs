//! A saved machine is switched off and on again: what is hidden, what is kept, and that nothing
//! tries to reach it meanwhile.

use std::cell::Cell;
use std::io::ErrorKind;
use std::net::TcpListener;

use rune::{Env, NetworkKind, NetworkStatus, Runtime};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_testing::{Home, Server};

use crate::connect::some_frames;
use crate::machines::{
    draft, edit_file, environments, open, pair_another, serve_two, switch_to, type_letter, write,
};
use crate::one_list::{pair_both, press_once_live, serve, serve_signed_in, started};
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::{FRAME, enter, scene, settle};

thread_local! {
    /// How far a test's clock has been moved on.
    static LATER: Cell<Millis> = const { Cell::new(0) };
}

fn clock() -> Millis {
    now() + LATER.get()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    let mut texts = elements.iter().filter_map(|one| one.text.as_deref());
    texts.any(|text| text.contains(words))
}

fn is_off(runtime: &Runtime<App>, id: &str) -> bool {
    let app = &runtime.state;
    let screen = app.machines.current.as_deref() == Some(id) || app.machines.parked(id).is_some();
    app.is_switched_off(id) && !screen
}

/// The switch in the row of the page "Environments".
fn turn(runtime: &mut Runtime<App>, id: &str) {
    environments(runtime);
    // It may have been pressed just now, and the second of two quick presses is none.
    wait_out_a_double_click(runtime);
    press(runtime, &format!("machine-switch:{id}"));
}

fn close_settings(runtime: &mut Runtime<App>) {
    if let Some(main) = runtime.state.main_mut() {
        main.close_settings();
    }
    settle(runtime);
}

fn switch_off(runtime: &mut Runtime<App>, id: &str) {
    turn(runtime, id);
    until(runtime, "it is off", |runtime| is_off(runtime, id));
    close_settings(runtime);
}

fn switch_on(runtime: &mut Runtime<App>, id: &str) {
    turn(runtime, id);
    until(runtime, "it is on", |runtime| {
        !runtime.state.is_switched_off(id) && runtime.state.machines.parked(id).is_some()
    });
    close_settings(runtime);
}

fn is_live(main: Option<&Main>) -> bool {
    main.is_some_and(|main| {
        matches!(main.view.connection, Connection::Connected { .. }) && !main.view.shell.copied
    })
}

fn both_are_live(runtime: &mut Runtime<App>, shown: &str, beside: &str) {
    until(runtime, "both servers", |runtime| {
        let app = &runtime.state;
        app.machines.current.as_deref() == Some(shown)
            && is_live(app.main())
            && is_live(app.machines.parked(beside))
    });
}

/// What a sleep of the computer leaves behind: another network, and the window seen again.
fn wake(runtime: &mut Runtime<App>) {
    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    runtime.window_focus(false);
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    some_frames(runtime);
    runtime.state.network_changed(wifi);
    runtime.window_focus(true);
    until(runtime, "the server that is on", |runtime| {
        is_live(runtime.state.main())
    });
    some_frames(runtime);
}

/// Stands where a server was, and sees who comes.
struct Door(TcpListener);

impl Door {
    fn at(port: u16) -> Self {
        let door = TcpListener::bind(("127.0.0.1", port)).expect("its port");
        door.set_nonblocking(true).expect("does not wait");
        Self(door)
    }

    fn is_knocked_at(&self) -> bool {
        match self.0.accept() {
            Ok(_) => true,
            Err(error) => {
                assert_eq!(error.kind(), ErrorKind::WouldBlock);
                false
            }
        }
    }
}

#[test]
fn off_hides_a_machine_and_on_brings_all_of_it_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    both_are_live(&mut runtime, &id_b, &id_a);
    until(&mut runtime, "its thread", |runtime| {
        open(runtime) == Some("two")
    });
    write(&mut runtime, "half written");

    // The one that is shown, with a thread of it open. The person stays on the page.
    turn(&mut runtime, &id_b);
    until(&mut runtime, "it is off", |runtime| is_off(runtime, &id_b));
    settle(&mut runtime);
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    let page = runtime.state.main().and_then(Main::settings_page);
    assert_eq!(page, Some(Page::Environments));
    assert!(says(&runtime, "Off · "));
    assert!(runtime.find(&format!("machine-pair:{id_b}")).is_none());
    assert!(runtime.find(&format!("machine-show:{id_b}")).is_none());
    close_settings(&mut runtime);
    assert!(runtime.find("one/card").is_some());
    assert!(runtime.find("two/card").is_none());
    assert_ne!(draft(&runtime), "half written");
    // Saved as it was, and the one that is shown now is the one to start with.
    assert_eq!(store.machines().len(), 2);
    assert_eq!(store.load().expect("a session").environment_id, id_a);

    // Something that leads there does not switch it on.
    switch_to(&mut runtime, &id_b);
    let said = runtime.state.main().expect("the first").notices_said();
    let is_told = |words: &String| words.contains("is switched off");
    assert!(said.iter().any(|(_, title, _)| is_told(title)), "{said:?}");
    assert!(is_off(&runtime, &id_b));

    // The same after another start.
    drop(runtime);
    let mut runtime = started(&store);
    until(&mut runtime, "the first server", |runtime| {
        is_live(runtime.state.main()) && runtime.find("one/card").is_some()
    });
    assert!(is_off(&runtime, &id_b));
    assert!(runtime.find("two/card").is_none());

    switch_on(&mut runtime, &id_b);
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    until(&mut runtime, "its threads", |runtime| {
        runtime.find("two/card").is_some()
    });
    both_are_live(&mut runtime, &id_a, &id_b);
    press(&mut runtime, "two/card");
    until(&mut runtime, "the thread with its draft", |runtime| {
        open(runtime) == Some("two") && draft(runtime) == "half written"
    });
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

#[test]
fn nothing_tries_to_reach_one_that_is_off() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    both_are_live(&mut runtime, &id_b, &id_a);
    switch_off(&mut runtime, &id_b);
    let port = b.port();
    tokio.block_on(b.kill());
    let door = Door::at(port);

    wake(&mut runtime);
    assert!(!door.is_knocked_at(), "after waking");
    drop(runtime);
    let mut runtime = started(&store);
    until(&mut runtime, "the first server", |runtime| {
        is_live(runtime.state.main())
    });
    wake(&mut runtime);
    environments(&mut runtime);
    some_frames(&mut runtime);
    assert!(is_off(&runtime, &id_b));
    assert!(!door.is_knocked_at(), "after a restart");

    // Which this would have seen.
    close_settings(&mut runtime);
    switch_on(&mut runtime, &id_b);
    until(&mut runtime, "an attempt", |_| door.is_knocked_at());
    drop(runtime);
    tokio.block_on(a.kill());
}

#[test]
fn a_late_answer_does_not_switch_it_on() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, session, link_b) = serve_signed_in(&tokio, &second, "two", "Second thread");
    let again = [0; 2].map(|_| tokio.block_on(b.new_pairing_url(&session)));
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    both_are_live(&mut runtime, &id_b, &id_a);
    switch_to(&mut runtime, &id_a);

    b.freeze();
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &again[0]);
    settle(&mut runtime);
    runtime.click("cancel-pairing");
    settle(&mut runtime);
    switch_off(&mut runtime, &id_b);
    assert_eq!(runtime.state.machines.asking(), 1);
    b.go_on();
    until(&mut runtime, "the late answer", |runtime| {
        runtime.state.machines.asking() == 0
    });
    some_frames(&mut runtime);
    assert!(is_off(&runtime, &id_b));
    assert!(store.switched_off().contains(&id_b));

    // Paired once more by hand, it is wanted.
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &again[1]);
    until(&mut runtime, "its thread", |runtime| {
        open(runtime) == Some("two")
    });
    until(&mut runtime, "it written down", |_| {
        store.switched_off().is_empty()
    });
    assert!(!runtime.state.is_switched_off(&id_b));
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// How many changes wait on the disk for a server.
fn waiting(store: &std::path::Path, id: &str) -> usize {
    let file = store.join("servers").join(id).join("queued.json");
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let all: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap_or_default();
    all.len()
}

#[test]
fn what_waits_for_it_goes_there_once_it_is_on() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let folder = own.path().join("app");
    let store = Store::new(&folder);
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    both_are_live(&mut runtime, &id_b, &id_a);
    press(&mut runtime, "one/card");
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });

    let port = b.port();
    tokio.block_on(b.kill());
    until(&mut runtime, "it is away", |runtime| {
        !is_live(runtime.state.machines.parked(&id_b))
    });
    press_once_live(&mut runtime, "two/card/row-buttons/row-settle");
    until(&mut runtime, "the waiting change", |_| {
        waiting(&folder, &id_b) == 1
    });
    switch_off(&mut runtime, &id_b);
    assert_eq!(waiting(&folder, &id_b), 1);

    // It is there again, and hears nothing. Nor does the other one get it.
    let b = tokio.block_on(Server::start(&second, port));
    wake(&mut runtime);
    drop(runtime);
    let mut runtime = started(&store);
    until(&mut runtime, "the first server", |runtime| {
        is_live(runtime.state.main())
    });
    some_frames(&mut runtime);
    assert_eq!(waiting(&folder, &id_b), 1);
    assert_eq!(waiting(&folder, &id_a), 0);

    switch_on(&mut runtime, &id_b);
    until(&mut runtime, "the change there", |runtime| {
        let there = runtime.state.machines.parked(&id_b);
        is_live(there)
            && there
                .and_then(|main| main.view.shell.thread("two"))
                .is_some_and(|row| row.settled && !row.pending)
    });
    until(&mut runtime, "nothing left to send", |_| {
        waiting(&folder, &id_b) == 0
    });
    let here = runtime.state.main().expect("the first server");
    let one = here.view.shell.thread("one").expect("its thread");
    assert!(!one.settled && !one.pending);
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

#[test]
fn one_that_is_removed_while_it_is_off_is_on_when_it_is_paired_anew() {
    const INSTEAD: &str = "Switch it off instead to keep it saved.";
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, session, link_b) = serve_signed_in(&tokio, &second, "two", "Second thread");
    let again = tokio.block_on(b.new_pairing_url(&session));
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    both_are_live(&mut runtime, &id_b, &id_a);

    // The question offers the switch, as long as it is on.
    environments(&mut runtime);
    crate::machines::in_row_menu(&mut runtime, &format!("machine-remove:{id_b}"));
    assert!(says(&runtime, INSTEAD));
    press(&mut runtime, "remove-cancel");
    switch_off(&mut runtime, &id_b);
    environments(&mut runtime);
    crate::machines::in_row_menu(&mut runtime, &format!("machine-remove:{id_b}"));
    assert!(!says(&runtime, INSTEAD));
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "remove-confirm");
    until(&mut runtime, "it is gone", |_| store.machines().len() == 1);
    assert!(store.switched_off().is_empty());
    close_settings(&mut runtime);

    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &again);
    // Its tabs went with it, so nothing of it is open.
    both_are_live(&mut runtime, &id_b, &id_a);
    assert!(!runtime.state.is_switched_off(&id_b));
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Another running app of this computer has switched one off. This one does not undo that, and lets
/// go of it too.
#[test]
fn two_running_apps_do_not_undo_each_other_and_with_none_on_the_start_offers_them() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    both_are_live(&mut runtime, &id_b, &id_a);
    let other = Store::in_home(&own.path().join("home"));
    other.switch_off(&id_a, true).expect("switched off");

    turn(&mut runtime, &id_b);
    until(&mut runtime, "none is on", |runtime| {
        is_off(runtime, &id_a) && is_off(runtime, &id_b)
    });
    settle(&mut runtime);
    assert_eq!(store.switched_off().len(), 2);
    drop(runtime);

    let mut runtime = started(&store);
    settle(&mut runtime);
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
    assert!(says(&runtime, "Every saved environment is switched off."));
    assert!(runtime.find(&format!("switch-on:{id_a}")).is_some());
    press(&mut runtime, &format!("switch-on:{id_b}"));
    until(&mut runtime, "it is shown", |runtime| {
        runtime.state.machines.current.as_ref() == Some(&id_b)
            && is_live(runtime.state.main())
            && runtime.find("two/card").is_some()
    });
    assert!(runtime.find("one/card").is_none());
    assert!(is_off(&runtime, &id_a));
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

#[test]
fn what_would_be_lost_is_asked_first() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    std::fs::write(folder.join("plain.txt"), "two").expect("a file");
    let store = Store::in_home(&own.path().join("home"));
    let mut runtime = started(&store);
    press(&mut runtime, "link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    let id = store.load().expect("a session").environment_id;
    crate::machines::show(&mut runtime, "one");
    edit_file(&mut runtime, "plain.txt");
    server.freeze();
    type_letter(&mut runtime, "Y");

    turn(&mut runtime, &id);
    assert!(says(&runtime, "Not saved or sent, and lost: plain.txt"));
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "switch-off-cancel");
    assert!(runtime.find("switch-off-question").is_none());
    assert!(!runtime.state.is_switched_off(&id));

    press(&mut runtime, &format!("machine-switch:{id}"));
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "switch-off-confirm");
    until(&mut runtime, "it is off", |runtime| is_off(runtime, &id));
    assert_eq!(store.machines().len(), 1);
    server.go_on();
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_server_that_is_away_for_long_can_be_disconnected_over_the_field() {
    LATER.set(0);
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, link) = serve(&tokio, &home, "one", "First thread");
    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some() && is_live(runtime.state.main())
    });
    let id = store.load().expect("a session").environment_id;
    tokio.block_on(server.kill());
    until(&mut runtime, "it is away", |runtime| {
        !is_live(runtime.state.main())
    });
    LATER.set(3_000);
    until(&mut runtime, "the banner", |runtime| {
        runtime.find("retry").is_some()
    });
    assert!(runtime.find("disconnect-server").is_none());

    LATER.set(21_000);
    until(&mut runtime, "the way out", |runtime| {
        runtime.find("disconnect-server").is_some()
    });
    // What has just come under the pointer takes no press.
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "disconnect-server");
    until(&mut runtime, "it is off", |runtime| is_off(runtime, &id));
    assert_eq!(store.machines().len(), 1);
}

#[test]
fn a_banner_that_has_just_come_offers_no_way_out() {
    let runtime = scene("offline-banner");
    assert!(runtime.find("retry").is_some());
    assert!(runtime.find("disconnect-server").is_none());
    let runtime = scene("offline-long");
    assert!(runtime.find("disconnect-server").is_some());
}
