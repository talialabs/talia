//! Settings, "Environments": every saved server and what is done to it there.

use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::pull_talk::Draft;
use talia_native_testing::{Home, Server};

use crate::machines::{
    draft, edit_file, hit, in_row_menu, open, serve_two, show, tab_to, type_letter, write,
};
use crate::one_list::serve;
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::{FRAME, enter, scene, settle};

fn started(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

fn page(runtime: &mut Runtime<App>) {
    crate::machines::environments(runtime);
}

fn on_page(runtime: &Runtime<App>) -> bool {
    runtime.state.main().and_then(Main::settings_page) == Some(Page::Environments)
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    if key == "remove-confirm" {
        wait_out_a_double_click(runtime);
    }
    runtime.click(key);
    settle(runtime);
}

/// The second line of a server's row.
fn state_of(runtime: &Runtime<App>, id: &str) -> String {
    let key = format!("machine-state:{id}");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(&key));
    found.and_then(|one| one.text.clone()).unwrap_or_default()
}

fn name_of(store: &Store, id: &str) -> String {
    let mut all = store.machines().into_iter();
    all.find(|one| one.environment_id == id)
        .map_or_else(String::new, |one| one.label)
}

fn asks(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().iter().any(|one| {
        one.path.contains("remove-question")
            && one.text.as_deref().is_some_and(|text| text.contains(words))
    })
}

/// What the question says is lost, asked of the server that is shown.
pub(crate) fn lost_on_removal(runtime: &mut Runtime<App>) -> String {
    let shown = runtime.state.machines.current.clone().unwrap_or_default();
    runtime.update(|app, _| app.ask_to_remove(Some(&shown)));
    let loses = runtime.state.machines.removing_loses.clone();
    loses.unwrap_or_default()
}

#[test]
fn a_server_is_added_renamed_pinned_and_removed_from_the_page_and_the_other_is_untouched() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let mut runtime = started(&store);
    press(&mut runtime, "link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    write(&mut runtime, "half written");

    // Given up: the page is there again.
    page(&mut runtime);
    press(&mut runtime, "add-another");
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
    press(&mut runtime, "cancel-pairing");
    assert!(on_page(&runtime));
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");

    // Added: the page is there again, and the window is still the first server's.
    press(&mut runtime, "add-another");
    press(&mut runtime, "link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "the second server", |runtime| {
        store.machines().len() == 2 && runtime.state.main().is_some()
    });
    let mut all = store.machines().into_iter();
    let id_b = all.find(|one| one.environment_id != id_a);
    let id_b = id_b.expect("the second").environment_id;
    assert!(on_page(&runtime));
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    assert!(runtime.state.machines.parked(&id_b).is_some());
    // The new one is saved first, and then the shown one is the current one again.
    until(&mut runtime, "the first is the current one", |_| {
        store.load().is_some_and(|now| now.environment_id == id_a)
    });
    until(
        &mut runtime,
        "its row saying that it is reached",
        |runtime| state_of(runtime, &id_b).starts_with("Connected \u{b7} "),
    );
    assert!(runtime.find(&format!("machine-pair:{id_b}")).is_none());

    press(&mut runtime, &format!("machine-pin:{id_b}"));
    assert!(runtime.find("saved-pinned").is_some());
    let before = name_of(&store, &id_b);
    in_row_menu(&mut runtime, &format!("machine-rename:{id_b}"));
    until(&mut runtime, "the dialog", |runtime| {
        runtime.find("rename-note").is_none() && runtime.find("rename-name").is_some()
    });
    press(&mut runtime, "rename-name");
    runtime.key(KeyEvent::from(Key::End));
    for letter in " two".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    press(&mut runtime, "rename-save");
    let after = format!("{before} two");
    until(&mut runtime, "the new name in the file", |runtime| {
        runtime.find("rename-name").is_none() && name_of(&store, &id_b) == after
    });
    drop(runtime);

    // Both outlast a restart.
    let mut runtime = started(&store);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one") && runtime.state.machines.parked(&id_b).is_some()
    });
    page(&mut runtime);
    let main = runtime.state.main().expect("main");
    assert!(main.machine_pinned(&id_b));
    let named = format!("More actions for {after}");
    let elements = runtime.elements();
    assert!(
        elements
            .iter()
            .any(|one| one.accessible_name.as_deref() == Some(named.as_str())),
        "{named}"
    );

    in_row_menu(&mut runtime, &format!("machine-remove:{id_b}"));
    press(&mut runtime, "remove-cancel");
    assert_eq!(store.machines().len(), 2);
    in_row_menu(&mut runtime, &format!("machine-remove:{id_b}"));
    press(&mut runtime, "remove-confirm");
    until(&mut runtime, "one server", |_| store.machines().len() == 1);
    assert!(on_page(&runtime));
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    assert!(runtime.state.machines.parked(&id_b).is_none());
    // One server: its row, no headings and nothing to choose.
    assert!(runtime.find(&format!("machine:{id_a}")).is_some());
    assert!(runtime.find("saved-pinned").is_none());
    assert!(runtime.find("saved-other").is_none());
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

#[test]
fn a_server_that_is_not_reached_says_so_and_removing_the_shown_one_stays_on_the_page() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let mut runtime = started(&store);
    press(&mut runtime, "link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    page(&mut runtime);
    press(&mut runtime, "add-another");
    press(&mut runtime, "link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "both", |runtime| {
        store.machines().len() == 2 && on_page(runtime)
    });
    let mut all = store.machines().into_iter();
    let id_b = all.find(|one| one.environment_id != id_a);
    let id_b = id_b.expect("the second").environment_id;

    tokio.block_on(b.kill());
    until(&mut runtime, "its row saying that it is gone", |runtime| {
        state_of(runtime, &id_b).starts_with("Not connected \u{b7} ")
    });
    // "Pair again" fills the address in, and giving it up comes back.
    press(&mut runtime, &format!("machine-pair:{id_b}"));
    let Screen::Pairing(pairing) = &runtime.state.screen else {
        panic!("not the pairing screen");
    };
    assert!(pairing.link.text.ends_with("/pair#token="));
    press(&mut runtime, "cancel-pairing");
    assert!(on_page(&runtime));
    assert_eq!(open(&runtime), Some("one"));

    // The shown one goes: the other has the window, and the page stays.
    in_row_menu(&mut runtime, &format!("machine-remove:{id_a}"));
    press(&mut runtime, "remove-confirm");
    until(&mut runtime, "one server", |_| store.machines().len() == 1);
    assert!(on_page(&runtime));
    assert!(runtime.find(&format!("machine:{id_b}")).is_some());
    assert!(runtime.find(&format!("machine:{id_a}")).is_none());
    // The last one: the first screen.
    in_row_menu(&mut runtime, &format!("machine-remove:{id_b}"));
    press(&mut runtime, "remove-confirm");
    until(&mut runtime, "the first screen", |runtime| {
        matches!(runtime.state.screen, Screen::Pairing(_))
    });
    drop(runtime);
    tokio.block_on(a.kill());
}

#[test]
fn removing_from_the_page_names_what_is_not_saved() {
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
    show(&mut runtime, "one");
    edit_file(&mut runtime, "plain.txt");
    server.freeze();
    type_letter(&mut runtime, "Y");
    page(&mut runtime);
    in_row_menu(&mut runtime, &format!("machine-remove:{id}"));
    assert!(asks(&runtime, "Not saved yet, and lost: plain.txt"));
    press(&mut runtime, "remove-cancel");
    assert_eq!(store.machines().len(), 1);
    server.go_on();
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The saved server that is not `id`.
fn second_of(store: &Store, id: &str) -> String {
    let mut all = store.machines().into_iter();
    let other = all.find(|one| one.environment_id != id);
    other.map_or_else(String::new, |one| one.environment_id)
}

fn place(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let mut found = { elements.iter() }.filter(|one| one.key.as_deref() == Some(key));
    found.find(|one| !one.exiting).expect("an element").rect
}

/// Down and up as a hand does it.
fn point_at(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

/// The page with two saved servers: A, which was paired first and has a draft, and B, shown.
struct Two {
    tokio: tokio::runtime::Runtime,
    servers: [Server; 2],
    _homes: [Home; 3],
    store: Store,
    runtime: Runtime<App>,
    id_a: String,
    id_b: String,
}

fn two() -> Two {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let mut runtime = started(&store);
    press(&mut runtime, "link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    write(&mut runtime, "not sent");
    page(&mut runtime);
    press(&mut runtime, "add-another");
    press(&mut runtime, "link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "both", |runtime| {
        store.machines().len() == 2 && on_page(runtime)
    });
    let id_b = second_of(&store, &id_a);
    Two {
        tokio,
        servers: [a, b],
        _homes: [first, second, own],
        store,
        runtime,
        id_a,
        id_b,
    }
}

impl Two {
    fn end(self) {
        drop(self.runtime);
        for server in self.servers {
            self.tokio.block_on(server.kill());
        }
    }
}

/// The second press of a double press lands on a question that has just come.
#[test]
fn a_double_press_does_not_answer_the_question_about_removal() {
    let mut two = two();
    let runtime = &mut two.runtime;
    let last = two.id_a.clone();
    in_row_menu(runtime, &format!("machine-remove:{last}"));
    let [x, y, width, height] = place(runtime, "remove-confirm");
    let point = [x + width / 2.0, y + height / 2.0];
    press(runtime, "remove-cancel");
    for _ in 0..90 {
        runtime.frame(FRAME);
    }
    point_at(runtime, point);
    runtime.update(|app, _| app.ask_to_remove(Some(&last)));
    runtime.frame(FRAME);
    assert_eq!(place(runtime, "remove-confirm"), [x, y, width, height]);
    point_at(runtime, point);
    settle(runtime);
    assert!(runtime.find("remove-confirm").is_some());
    assert_eq!(two.store.machines().len(), 2);
    two.end();
}

/// A row that went with the first press brings another switch to where the pointer is, and a machine
/// with nothing to lose is switched off at once.
#[test]
fn the_second_of_two_quick_presses_switches_no_machine_off() {
    let mut two = two();
    let runtime = &mut two.runtime;
    let switch = format!("machine-switch:{}", two.id_b);
    runtime.update(|app, _| app.ask_to_remove(Some(&two.id_a)));
    settle(runtime);
    wait_out_a_double_click(runtime);
    let rect @ [x, y, width, height] = place(runtime, &switch);
    let point = [x + width / 2.0, y + height / 2.0];
    // The first one is for the question over it.
    point_at(runtime, point);
    runtime.update(|app, _| app.ask_to_remove(None));
    let there = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.key.as_deref() == Some("remove-over"))
    };
    let mut frames = 0;
    while there(runtime) {
        runtime.frame(FRAME);
        frames += 1;
        assert!(frames < 30, "too late for a second press");
    }
    assert_eq!(place(runtime, &switch), rect);
    point_at(runtime, point);
    crate::connect::some_frames(runtime);
    assert!(two.store.switched_off().is_empty(), "it was for the other");

    wait_out_a_double_click(runtime);
    point_at(runtime, point);
    let store = two.store.clone();
    until(runtime, "it is off", |_| store.switched_off().len() == 1);
    two.end();
}

#[test]
fn the_question_about_removal_names_what_was_written_and_not_sent() {
    let mut two = two();
    in_row_menu(&mut two.runtime, &format!("machine-remove:{}", two.id_a));
    let words = "Not sent, and lost: what is written for \u{201c}First thread\u{201d}";
    assert!(asks(&two.runtime, words));
    two.end();
}

/// Drafts of pull requests are read from the disk when the screen is made, and go with it.
#[test]
fn the_question_about_removal_names_drafts_of_pull_requests() {
    let mut two = two();
    let draft = Draft {
        text: "looks good".into(),
        ..Draft::default()
    };
    drop(two.runtime);
    let drafts = [("p:github.com/a/b#1".to_owned(), draft)].into();
    two.store
        .keep_pull_drafts(&two.id_a, &drafts)
        .expect("kept");
    two.runtime = started(&two.store);
    // One is shown and the other stands beside it: then both screens are there.
    until(&mut two.runtime, "both again", |runtime| {
        let machines = &runtime.state.machines;
        machines.parked(&two.id_a).is_some() || machines.parked(&two.id_b).is_some()
    });
    page(&mut two.runtime);
    in_row_menu(&mut two.runtime, &format!("machine-remove:{}", two.id_a));
    let words = "a review of 1 pull request";
    assert!(asks(&two.runtime, words));
    two.end();
}

/// What is written while the question stands is named before it is deleted, and a question that
/// was left with the settings is not there on the way back.
#[test]
fn an_old_question_about_removal_deletes_nothing_it_did_not_name() {
    let mut two = two();
    let shown = two.runtime.state.machines.current.clone().expect("shown");
    in_row_menu(&mut two.runtime, &format!("machine-remove:{shown}"));
    two.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.write_comment("issue");
        main.issues.comment = TextEdit::new("half a comment");
    });
    settle(&mut two.runtime);
    press(&mut two.runtime, "remove-confirm");
    settle(&mut two.runtime);
    assert_eq!(two.store.machines().len(), 2);
    assert!(asks(&two.runtime, "what is written on 1 issue"));

    two.runtime
        .update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut two.runtime);
    assert_eq!(two.runtime.state.machines.removing, None);
    two.end();
}

/// The removal is answered after the person went on to another page of the settings.
#[test]
fn a_removal_does_not_open_another_page_of_the_next_server() {
    let mut two = two();
    let shown = two.runtime.state.machines.current.clone().expect("shown");
    let gone = shown.clone();
    two.runtime.update(move |app, tx| {
        app.main_mut().expect("main").open_settings(Page::Providers);
        app.remove_machine(&gone, tx);
    });
    let store = two.store.clone();
    until(&mut two.runtime, "the other server", |runtime| {
        store.machines().len() == 1
            && runtime.state.machines.current.as_ref() != Some(&shown)
            && runtime.state.main().is_some()
    });
    let page = two.runtime.state.main().and_then(Main::settings_page);
    assert_eq!(page, None);
    two.end();
}

#[test]
fn every_button_of_a_row_is_reached_and_pressed_by_keyboard() {
    for with in [Key::Enter, Key::Text(" ".to_owned())] {
        let mut runtime = scene("environments");
        page(&mut runtime);
        tab_to(&mut runtime, "machine-pin:laptop");
        // The first line of the "…", and the last.
        for (line, asks, no) in [
            (Key::Home, "rename-name", "rename-cancel"),
            (Key::End, "remove-confirm", "remove-cancel"),
        ] {
            tab_to(&mut runtime, "machine-more:laptop");
            hit(&mut runtime, with.clone());
            hit(&mut runtime, line);
            hit(&mut runtime, with.clone());
            assert!(runtime.find(asks).is_some(), "{asks} {with:?}");
            tab_to(&mut runtime, no);
            hit(&mut runtime, with.clone());
            assert!(runtime.find(asks).is_none(), "{asks} {with:?}");
            let back = runtime.elements().into_iter().find(|one| one.focused);
            let back = back.and_then(|one| one.key);
            assert_eq!(back.as_deref(), Some("machine-more:laptop"), "{with:?}");
        }

        tab_to(&mut runtime, "machine-show:laptop");
        tab_to(&mut runtime, "add-another");
        hit(&mut runtime, with.clone());
        assert!(
            matches!(runtime.state.screen, Screen::Pairing(_)),
            "{with:?}"
        );
    }
}

fn palette(runtime: &mut Runtime<App>, words: &str) {
    let mods = Mods {
        cmd: true,
        ..Mods::default()
    };
    let key = Key::Text("k".to_owned());
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
    hit(runtime, Key::Enter);
}

#[test]
fn the_palette_finds_the_page_and_what_is_done_there() {
    let mut runtime = scene("environments");
    palette(&mut runtime, "connections");
    assert!(on_page(&runtime));

    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    palette(&mut runtime, "rename laptop");
    assert!(runtime.find("rename-name").is_some());
    press(&mut runtime, "rename-cancel");

    palette(&mut runtime, "remove laptop");
    assert!(on_page(&runtime));
    assert!(asks(&runtime, "Laptop"));
    press(&mut runtime, "remove-cancel");

    palette(&mut runtime, "add environment");
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
}
