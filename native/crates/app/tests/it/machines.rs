//! The servers this app knows: adding one, switching, removing one, and one that cannot be reached.

use std::cell::Cell;

use rune::{ClipboardContent, Env, Key, KeyEvent, Mods, Runtime, TextEdit};
use serde_json::json;
use talia_native::app::notices::Notice;
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native::app::threads::Stage;
use talia_native::app::{App, Screen, Server as Shown};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::send::Picture;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Event, News, Refusal};
use talia_native_testing::{Home, Server};

use crate::attached_words::told;
use crate::server::{now, until};
use crate::settings_chat::{hold_pictures, wait_for_pictures};
use crate::threads::wait_out_a_double_click;
use crate::window::main_of;
use crate::workflows::calls;
use crate::{FRAME, enter, scene, settle};

/// The open thread of the shown server.
pub(crate) fn open(runtime: &Runtime<App>) -> Option<&str> {
    let main = runtime.state.main()?;
    main.thread().map(|thread| thread.id.as_str())
}

pub(crate) fn write(runtime: &mut Runtime<App>, text: &str) {
    runtime.click("message");
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    // What was typed is in the field from the next frame on.
    runtime.frame(FRAME);
}

/// Starts a new thread and waits until a message would start it. Its id.
fn begin(runtime: &mut Runtime<App>) -> String {
    runtime.click("new-thread");
    crate::take_the_current(runtime);
    until(runtime, "the new thread's page", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let branches = main.new_draft().is_some_and(|draft| draft.refs.is_some());
            branches && main.selection().is_some_and(|one| !one.model.is_empty())
        })
    });
    let main = runtime.state.main().expect("a server is shown");
    main.new_draft().expect("a new thread").row.id.clone()
}

/// Goes to a new thread that the server has not got.
fn show_new(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread(thread);
        }
    });
    runtime.frame(FRAME);
}

/// "Environments" of the settings, over what is shown, with its list. The map of
/// it has its own tests (`machines_map`).
pub(crate) fn environments(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a server is shown");
        main.open_settings(Page::Environments);
        app.machines.map.as_list = true;
    });
    settle(runtime);
}

/// The pairing screen, for another server that is then shown. "Add environment" of the settings, which
/// goes back to them, is tried in `environments_page`.
pub(crate) fn pair_another(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.add_machine());
    settle(runtime);
}

/// Another server's screen, as a press on something of it brings it.
pub(crate) fn switch_to(runtime: &mut Runtime<App>, id: &str) {
    let id = id.to_owned();
    runtime.update(move |app, tx| app.switch_machine(&id, tx));
    settle(runtime);
}

/// "Open" of the settings, for a server that has no screen.
pub(crate) fn open_unopened(runtime: &mut Runtime<App>, id: &str) {
    environments(runtime);
    runtime.click(&format!("machine-show:{id}"));
    settle(runtime);
}

/// A line of the "…" of a machine's row, by its key: "machine-rename:…" or "machine-remove:…".
pub(crate) fn in_row_menu(runtime: &mut Runtime<App>, line: &str) {
    let (_, id) = line.split_once(':').expect("whose it is");
    runtime.click(&format!("machine-more:{id}"));
    settle(runtime);
    runtime.click(line);
    settle(runtime);
}

/// "Remove" in the menu of a row of the settings, answered with yes, and out of them again.
pub(crate) fn forget(runtime: &mut Runtime<App>, id: &str) {
    environments(runtime);
    in_row_menu(runtime, &format!("machine-remove:{id}"));
    wait_out_a_double_click(runtime);
    runtime.click("remove-confirm");
    if let Some(main) = runtime.state.main_mut() {
        main.close_settings();
    }
    settle(runtime);
}

pub(crate) fn draft(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("a server is shown");
    main.draft.text.to_string()
}

#[test]
fn two_servers_are_switched_between_and_removed() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let serve = |home: &Home, thread: &'static str, title: &'static str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, thread, title).await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        })
    };
    let (a, link_a) = serve(&first, "one", "First thread");
    let (b, link_b) = serve(&second, "two", "Second thread");

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    assert!(runtime.find("cancel-pairing").is_none());
    runtime.click("link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    write(&mut runtime, "half written");

    // Another one.
    pair_another(&mut runtime);
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
    runtime.click("cancel-pairing");
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    // Escape is that way back too, from the field as well.
    pair_another(&mut runtime);
    runtime.click("link");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "the second server", |runtime| {
        open(runtime) == Some("two")
    });
    let id_b = store.load().expect("a session").environment_id;
    assert_ne!(id_a, id_b);
    assert_eq!(store.machines().len(), 2);
    assert_eq!(draft(&runtime), "");

    // Back, to what was left there.
    switch_to(&mut runtime, &id_a);
    until(&mut runtime, "the first server again", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(draft(&runtime), "half written");
    assert!(runtime.state.machines.parked(&id_b).is_some());
    assert_eq!(store.load().expect("a session").environment_id, id_a);

    // The one that is not shown goes away.
    tokio.block_on(b.kill());
    until(&mut runtime, "the second server being gone", |runtime| {
        let kept = runtime.state.machines.parked(&id_b);
        kept.is_some_and(|main| matches!(main.view.connection, Connection::Waiting { .. }))
    });
    switch_to(&mut runtime, &id_b);
    // Shown again, it tries at once; then it says again that it cannot.
    until(&mut runtime, "what to do about it", |runtime| {
        runtime.find("retry").is_some() && runtime.find("pair-again").is_some()
    });
    switch_to(&mut runtime, &id_a);
    until(&mut runtime, "the first server again", |runtime| {
        open(runtime) == Some("one")
    });

    // It is forgotten only after the question.
    environments(&mut runtime);
    in_row_menu(&mut runtime, &format!("machine-remove:{id_b}"));
    settle(&mut runtime);
    runtime.click("remove-cancel");
    settle(&mut runtime);
    assert_eq!(store.machines().len(), 2);
    forget(&mut runtime, &id_b);
    until(&mut runtime, "it is gone", |_| store.machines().len() == 1);
    assert!(runtime.state.machines.parked(&id_b).is_none());
    assert_eq!(open(&runtime), Some("one"));

    // The last one too: the first screen again, with nowhere to go back to.
    forget(&mut runtime, &id_a);
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
    assert!(runtime.find("cancel-pairing").is_none());
    until(&mut runtime, "none is saved", |_| store.load().is_none());
    drop(runtime);
    tokio.block_on(a.kill());
}

/// The sidebar has no list of the servers, and no sign while all is well.
#[test]
fn the_settings_have_the_servers_and_the_sidebar_names_none() {
    let mut runtime = scene("environments");
    for key in ["environments", "environments-lost"] {
        assert!(runtime.find(key).is_none(), "{key}");
    }
    environments(&mut runtime);
    for id in ["workshop", "laptop"] {
        assert!(runtime.find(&format!("machine:{id}")).is_some(), "{id}");
    }
    assert!(runtime.find("machine-show:workshop").is_none());
}

/// The web app's cases (`parseRemotePairingFields`).
#[test]
fn the_two_pairing_fields_are_read_as_the_web_reads_them() {
    let read = |host, code| {
        talia_native_client::Pairing::from_fields(host, code)
            .map(|one| (one.origin, one.code))
            .map_err(|error| error.to_string())
    };
    let both = |origin: &str, code: &str| Ok((origin.to_owned(), code.to_owned()));
    let refused = |words: &str| Err(words.to_owned());
    assert_eq!(
        read("box.example", " CODE "),
        both("https://box.example", "CODE")
    );
    assert_eq!(
        read("localhost:4773", "A"),
        both("https://localhost:4773", "A")
    );
    assert_eq!(
        read("http://127.0.0.1:4773/", "A"),
        both("http://127.0.0.1:4773", "A")
    );
    // A link goes before the code field, also a hosted one and one without a scheme.
    assert_eq!(
        read("http://127.0.0.1:4773/pair#token=LINK", "OTHER"),
        both("http://127.0.0.1:4773", "LINK")
    );
    assert_eq!(
        read("app.example/pair?host=box.example#token=X", "OTHER"),
        both("https://box.example", "X")
    );
    assert_eq!(
        read(
            "app.example/pair?host=http://box.example:4773#token=X",
            "OTHER"
        ),
        both("http://box.example:4773", "X")
    );
    // A hosted link that names no server is not taken for the server itself.
    assert_eq!(
        read(
            "https://app.example/pair?host=ftp%3A%2F%2Fbox#token=X",
            "OTHER"
        ),
        refused("The server this link names is not an address.")
    );
    assert_eq!(read(" ", "A"), refused("Enter a backend host."));
    assert_eq!(read("", ""), refused("Enter a backend host."));
    assert_eq!(read("box.example", "  "), refused("Enter a pairing code."));
}

/// Leaving the page while it asks does not lose the pairing: by then the code is used up and the
/// server has a client for this app.
#[test]
fn a_pairing_whose_page_was_left_is_still_kept() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let serve = |home: &Home, thread: &'static str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, thread, "The lamp").await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        })
    };
    let (_a, link_a) = serve(&first, "one");
    let (b, link_b) = serve(&second, "two");

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    write(&mut runtime, "half written");

    b.freeze();
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link_b);
    settle(&mut runtime);
    runtime.click("cancel-pairing");
    assert_eq!(open(&runtime), Some("one"));
    b.go_on();
    until(&mut runtime, "the second server being kept", |runtime| {
        runtime.state.machines.known.len() == 2
    });
    // It is connected like every saved one, and it is said that it was added.
    until(&mut runtime, "its threads in the list", |runtime| {
        runtime.find("two/card").is_some()
    });
    let said = runtime.elements().iter().any(|one| {
        let text = one.text.as_deref();
        text.is_some_and(|text| text.starts_with("Paired with “"))
    });
    assert!(said);
    // What is shown stays, and it is still the one the next start opens.
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    assert_eq!(store.load().expect("a session").environment_id, id_a);
}

/// A server removed while the answer to pairing it again was on its way stays removed.
#[test]
fn a_late_answer_does_not_bring_a_removed_server_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (_a, link_a) = crate::one_list::serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = tokio.block_on(async {
        let server = Server::start(&second, 0).await;
        let session = server.pair().await;
        server.create_project(&second, &session).await;
        server.create_thread(&session, "two", "Second thread").await;
        let paired = server.new_pairing_url(&session).await;
        let again = server.new_pairing_url(&session).await;
        (server, [paired, again])
    });
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = crate::one_list::pair_both(&store, &link_a, &link_b[0]);

    let mut runtime = crate::one_list::started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        runtime.find("one/card").is_some() && runtime.find("two/card").is_some()
    });
    runtime.click("one/card");
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    b.freeze();
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link_b[1]);
    settle(&mut runtime);
    runtime.click("cancel-pairing");
    forget(&mut runtime, &id_b);
    until(&mut runtime, "it is gone", |_| store.machines().len() == 1);
    assert_eq!(runtime.state.machines.asking(), 1);
    b.go_on();
    until(&mut runtime, "the late answer", |runtime| {
        runtime.state.machines.asking() == 0
    });
    settle(&mut runtime);
    assert_eq!(store.machines().len(), 1);
    assert_eq!(runtime.state.machines.known.len(), 1);
    assert!(runtime.state.machines.parked(&id_b).is_none());
}

/// What stands under a filled field is where Connect goes, also after the link was edited.
#[test]
fn the_warning_of_a_filled_link_says_where_connect_goes() {
    let mut runtime = scene("environments");
    runtime.update(|app, _| {
        app.add_machine();
        let Screen::Pairing(form) = &mut app.screen else {
            panic!("not the pairing screen");
        };
        form.link = TextEdit::new("app.example/pair?host=box.example#token=X");
        form.filled = Some(("a link".to_owned(), scenes::NOW));
    });
    settle(&mut runtime);
    let says_where = runtime.elements().iter().any(|one| {
        { one.text.as_deref() }
            .is_some_and(|text| text.contains("pairs this app with https://box.example"))
    });
    assert!(says_where);
}

#[test]
fn the_question_about_forgetting_a_server_says_where_it_is() {
    let mut runtime = scene("environments");
    environments(&mut runtime);
    in_row_menu(&mut runtime, "machine-remove:laptop");
    settle(&mut runtime);
    let says_where = runtime.elements().iter().any(|one| {
        one.path.contains("remove-question") && { one.accessible_name.as_deref() }
            .is_some_and(|name| name.contains("127.0.0.1:4773"))
    });
    assert!(says_where);
}

/// Tab, until the control with this key has the keyboard.
pub(crate) fn tab_to(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..200 {
        runtime.key(KeyEvent::from(Key::Tab));
        settle(runtime);
        let focused = runtime.elements().into_iter().find(|one| one.focused);
        if focused.is_some_and(|one| one.path.ends_with(&format!("/{key}"))) {
            return;
        }
    }
    panic!("Tab does not reach {key}");
}

pub(crate) fn hit(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

#[test]
fn the_keyboard_reaches_and_presses_the_buttons_of_the_banner() {
    for press in [Key::Enter, Key::Text(" ".to_owned())] {
        let mut runtime = scene("offline-banner");
        tab_to(&mut runtime, "retry");
        tab_to(&mut runtime, "pair-again");
        hit(&mut runtime, press.clone());
        assert!(
            matches!(runtime.state.screen, Screen::Pairing(_)),
            "{press:?}"
        );
    }
}

thread_local! {
    static LATER: Cell<Millis> = const { Cell::new(0) };
}

/// A clock that stands until [`read`], so that how long a question stood is not up to the machine.
fn standing() -> Millis {
    1_800_000_000_000 + LATER.get()
}

/// Long enough to have read a question.
fn read() {
    LATER.set(LATER.get() + 600);
}

/// A real server with two threads, and what pairs with it.
pub(crate) fn serve_two(tokio: &tokio::runtime::Runtime, home: &Home) -> (Server, Vec<String>) {
    tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        server.create_thread(&session, "two", "Second thread").await;
        let mut links = Vec::new();
        for _ in 0..4 {
            links.push(server.new_pairing_url(&session).await);
        }
        (server, links)
    })
}

/// Opens a thread of the shown server and waits for it.
pub(crate) fn show(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread(thread);
        }
    });
    until(runtime, "the thread", |runtime| {
        open(runtime) == Some(thread)
    });
}

/// "Files…" of the attach button, which offers a secret too on this server. Until the server has said
/// so, which may be after the thread is there, the button opens the chooser itself.
fn choose_files(runtime: &mut Runtime<App>) {
    let pane = runtime.state.main().expect("the main screen").pane();
    let trigger = format!("attach-{pane:?}-trigger");
    until(runtime, "what the server can do", |runtime| {
        runtime.find(&trigger).is_some()
    });
    runtime.click(&trigger);
    runtime.frame(FRAME);
    runtime.click("attach-files");
}

fn attached(runtime: &Runtime<App>) -> (usize, usize) {
    let main = runtime.state.main().expect("a server is shown");
    (main.pictures().len(), main.files().len())
}

#[test]
fn pairing_again_loses_nothing_and_another_address_is_asked_about() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let chosen = own.path().join("notes.txt");
    std::fs::write(&chosen, "the lamp").expect("a file");

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");

    // Files chosen for a thread that is not open any more go nowhere.
    choose_files(&mut runtime);
    show(&mut runtime, "two");
    runtime
        .resolve_file_dialog_files(Some(vec![chosen.clone()]))
        .expect("the chooser is open");
    runtime.frame(FRAME);
    assert_eq!(attached(&runtime), (0, 0));
    show(&mut runtime, "one");
    assert_eq!(attached(&runtime), (0, 0));
    choose_files(&mut runtime);
    runtime
        .resolve_file_dialog_files(Some(vec![chosen]))
        .expect("the chooser is open");
    until(&mut runtime, "the file being sent", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.files().len() == 1 && main.files_ready())
    });
    write(&mut runtime, "half written");
    crate::pasted::paste(&mut runtime, &crate::pasted::invented());

    // The same server again: what was written for it is still there.
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &links[1]);
    until(&mut runtime, "the server again", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");
    assert_eq!(draft(&runtime), "notes.txt · 8 B half written");
    assert_eq!(attached(&runtime), (0, 1));
    // The key that waited still does.
    assert!(runtime.find("pasted-keys").is_some());

    // Under another address it is given its place only after the question.
    let was = store.load().expect("a session").origin;
    pair_another(&mut runtime);
    for (link, answer) in [
        (&links[2], "replace-cancel"),
        (&links[3], "replace-confirm"),
    ] {
        let elsewhere = link.replace("127.0.0.1", "localhost");
        assert_ne!(&elsewhere, link);
        runtime.click("link");
        enter(&mut runtime, &elsewhere);
        until(&mut runtime, "the question", |runtime| {
            runtime.find("replace-confirm").is_some()
        });
        assert!(runtime.find("connect").is_none());
        assert!(runtime.find("cancel-pairing").is_none());
        // Neither the second press of a double click nor Enter answers it or throws it away.
        runtime.click("replace-confirm");
        runtime.click("replace-cancel");
        runtime.click("link");
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(FRAME);
        assert!(runtime.find("replace-confirm").is_some());
        assert_eq!(store.load().expect("a session").origin, was);
        read();
        runtime.click(answer);
    }
    let origin = || store.load().expect("a session").origin;
    until(&mut runtime, "the new address is saved", |_| {
        origin() != was
    });
    let now = origin();
    assert!(now.starts_with("http://localhost:"), "{now}");
    assert_eq!(store.machines().len(), 1);
    until(&mut runtime, "the server at its new address", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");
    assert_eq!(draft(&runtime), "notes.txt · 8 B half written");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Opens a file beside the shown thread, with the keyboard at its start.
pub(crate) fn edit_file(runtime: &mut Runtime<App>, path: &'static str) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a server is shown");
        main.open_surface(Surface::File(path.to_owned()));
    });
    until(runtime, "the file", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.editing(path).is_some()) && runtime.find("editor").is_some()
    });
    runtime.click("editor");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a server is shown");
        let edit = main.file_editor_mut(path).expect("the editor");
        (edit.anchor, edit.focus) = (0, 0);
    });
}

pub(crate) fn type_letter(runtime: &mut Runtime<App>, letter: &str) {
    runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    settle(runtime);
}

/// The text of a file as it stands in its editor.
fn in_editor(runtime: &Runtime<App>, path: &str) -> Option<String> {
    let editing = runtime.state.main()?.editing(path)?;
    Some(editing.edit.text.to_string())
}

fn pair_again(runtime: &mut Runtime<App>, link: &str) {
    pair_another(runtime);
    runtime.click("link");
    enter(runtime, link);
}

#[test]
fn unsaved_text_of_a_file_is_there_after_pairing_again() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    let (asked, plain) = (folder.join("asked.txt"), folder.join("plain.txt"));
    std::fs::write(&asked, "one").expect("a file");
    std::fs::write(&plain, "two").expect("a file");
    let disk = |file: &std::path::Path| std::fs::read_to_string(file).expect("the file");

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");

    // Somebody else changed the file: what was typed waits for an answer and is only here.
    edit_file(&mut runtime, "asked.txt");
    std::fs::write(&asked, "an agent").expect("a change");
    type_letter(&mut runtime, "X");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("conflict").is_some()
    });
    pair_again(&mut runtime, &links[1]);
    // The file is shown again by itself, with the text and the question.
    until(&mut runtime, "the question again", |runtime| {
        runtime.find("conflict").is_some()
    });
    assert_eq!(in_editor(&runtime, "asked.txt").as_deref(), Some("Xone"));
    assert_eq!(disk(&asked), "an agent");
    runtime.click("keep-mine");
    until(&mut runtime, "mine on the disk", |_| disk(&asked) == "Xone");

    // The server hangs while more is typed, so nothing of it is on the disk.
    edit_file(&mut runtime, "plain.txt");
    server.freeze();
    type_letter(&mut runtime, "Y");
    for _ in 0..100 {
        runtime.frame(FRAME);
    }
    assert_eq!(disk(&plain), "two");
    server.go_on();
    pair_again(&mut runtime, &links[2]);
    until(&mut runtime, "the text on the disk", |_| {
        disk(&plain) == "Ytwo"
    });
    until(&mut runtime, "the file again", |runtime| {
        runtime.find("editor").is_some()
            && in_editor(runtime, "plain.txt").as_deref() == Some("Ytwo")
    });
    assert_eq!(disk(&asked), "Xone");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_new_thread_that_was_not_answered_is_not_sent_to_a_new_address() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    let thread = begin(&mut runtime);
    write(&mut runtime, "start this");
    let new = runtime.state.main().and_then(|main| main.thread_id());
    assert_eq!(new, Some(thread.as_str()));

    // Sent to a server that hangs and then goes: no answer comes, and it waits for a connection.
    let was = server.origin.clone();
    server.freeze();
    assert_eq!(draft(&runtime), "start this");
    assert_eq!(stage(&runtime), Some(Stage::Writing));
    runtime.update(|app, tx| {
        if let Some(main) = app.main_mut() {
            main.send(tx);
        }
    });
    let said = runtime.state.main().and_then(|main| main.notice.clone());
    assert_eq!(
        stage(&runtime),
        Some(Stage::Sending("start this".into())),
        "{said:?}"
    );
    tokio.block_on(server.kill());
    until(&mut runtime, "the server being gone", |runtime| {
        let main = runtime.state.main();
        let waits =
            main.is_some_and(|main| matches!(main.view.connection, Connection::Waiting { .. }));
        // The banner that offers it comes once the connection has been away for a moment.
        if waits && runtime.find("pair-again").is_none() {
            read();
        }
        waits && runtime.find("pair-again").is_some()
    });

    // It comes back at another address and is given its place.
    let server = tokio.block_on(Server::start(&home, 0));
    assert_ne!(server.origin, was);
    // It hears the pointer once it has stood there for a moment.
    runtime.frame(FRAME);
    runtime.frame(1.0);
    runtime.click("pair-again");
    runtime.click("link");
    enter(&mut runtime, &server.pairing_url);
    until(&mut runtime, "the question", |runtime| {
        runtime.find("replace-confirm").is_some()
    });
    read();
    runtime.click("replace-confirm");
    until(&mut runtime, "the server at its new address", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            matches!(main.view.connection, Connection::Connected { .. }) && main.view.shell.loaded
        })
    });
    // Nothing was done since: the thread that was open is open, and it says what happened.
    let main = runtime.state.main().expect("a server is shown");
    assert_eq!(main.thread_id(), Some(thread.as_str()));
    let said = main.notice.clone().unwrap_or_default();
    let unknown = "It is not known whether the thread was started.";
    assert!(said.starts_with(unknown), "{said:?}");
    assert_eq!(stage(&runtime), Some(Stage::Writing));
    assert_eq!(draft(&runtime), "start this");
    let main = runtime.state.main().expect("a server is shown");
    assert_eq!(main.view.shell.threads.len(), 2);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// How far the new thread that is open is.
fn stage(runtime: &Runtime<App>) -> Option<Stage> {
    let main = runtime.state.main().expect("a server is shown");
    main.new_draft().map(|draft| draft.stage.clone())
}

pub(crate) fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("a folder");
    for entry in std::fs::read_dir(from).expect("a folder") {
        let entry = entry.expect("an entry");
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().expect("a kind");
        if kind.is_dir() {
            copy(&path, &to);
        } else if kind.is_file() {
            std::fs::copy(path, to).expect("a copy");
        }
    }
}

#[test]
fn what_was_under_way_comes_back_when_the_server_is_paired_again() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    let thread = begin(&mut runtime);
    write(&mut runtime, "with a picture");
    show(&mut runtime, "one");
    write(&mut runtime, "on its way");

    // The machine hangs: the message and the new thread's picture are sent and not answered.
    server.freeze();
    let send = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| {
            if let Some(main) = app.main_mut() {
                main.send(tx);
            }
        });
    };
    send(&mut runtime);
    assert_eq!(draft(&runtime), "");
    show_new(&mut runtime, &thread);
    assert_eq!(draft(&runtime), "with a picture");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            let picture = Picture::new("lamp.png", crate::server::PNG.to_vec());
            main.attach(picture.expect("a picture"));
        }
    });
    send(&mut runtime);
    let Some(Stage::Sending(words)) = stage(&runtime) else {
        panic!("it is being sent");
    };
    assert_eq!(told(&words), "with a picture <lamp.png>");

    // A file on a slow disk is still being read for the other thread.
    let gate = hold_pictures(&mut runtime);
    let notes = own.path().join("notes.txt");
    std::fs::write(&notes, "tides").expect("a file");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a server is shown");
        main.set_picture_waker(Some(std::sync::Arc::new(|| {})));
        main.attach_path("one", &notes);
        assert_eq!(main.pictures_coming("one"), 1);
    });

    // A refusal that nobody has read yet.
    if let Some(main) = runtime.state.main_mut() {
        main.notify(Notice::error("The disk is full.").stays());
    }

    // What it has on disk comes up at another address, and is paired instead.
    let copied = Home::new();
    for folder in ["base", "home", "project"] {
        copy(&home.path().join(folder), &copied.path().join(folder));
    }
    let other = tokio.block_on(Server::start(&copied, 0));
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &other.pairing_url);
    until(&mut runtime, "the question", |runtime| {
        runtime.find("replace-confirm").is_some()
    });
    read();
    runtime.click("replace-confirm");
    until(&mut runtime, "the other server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            matches!(main.view.connection, Connection::Connected { .. }) && main.view.shell.loaded
        })
    });
    show(&mut runtime, "one");
    until(&mut runtime, "the message back", |runtime| {
        draft(runtime) == "on its way"
    });
    drop(gate);
    wait_for_pictures(&mut runtime, "one");
    assert_eq!(attached(&runtime), (0, 1));
    show_new(&mut runtime, &thread);
    assert_eq!(stage(&runtime), Some(Stage::Writing));
    assert!(draft(&runtime).starts_with("with a picture lamp.png · "));
    assert_eq!(attached(&runtime), (1, 0));
    // It lies under what was said since: the pointer spreads them out.
    let front = { runtime.elements().into_iter() }
        .find(|one| one.path.contains("/notices/") && one.role == "alert")
        .expect("a message")
        .rect;
    runtime.pointer_move(front[0] + 20.0, front[1] + front[3] / 2.0);
    settle(&mut runtime);
    let said = runtime.elements().into_iter();
    let said: Vec<String> = said.filter_map(|one| one.label).collect();
    assert!(
        said.iter().any(|label| label == "The disk is full."),
        "{said:?}"
    );
    drop(runtime);
    tokio.block_on(server.kill());
    tokio.block_on(other.kill());
}

#[test]
fn a_paste_goes_only_to_the_shell_it_was_asked_for() {
    let mut runtime = scene("terminal");
    let main = runtime.state.main().expect("main");
    let first = main.thread_id().expect("a thread").to_owned();
    let Shown::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let metadata = { actions.iter() }
        .find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "subscribeTerminalMetadata" => {
                Some(*number)
            }
            _ => None,
        })
        .expect("the list is followed");
    // Once the server has listed the shells, a new one has a plain number.
    runtime.update(|app, _| {
        let news = News::Values(vec![serde_json::json!({"type": "snapshot", "terminals": [{
            "threadId": first, "terminalId": "term-1", "label": "cargo",
            "hasRunningSubprocess": false,
        }]})]);
        let main = app.main_mut().expect("main");
        main.heard(Event::Streamed {
            number: metadata,
            news,
        });
        main.open_thread("t2");
        main.new_terminal();
        main.terminal_measured("term-1", 60, 30);
    });
    settle(&mut runtime);
    answer_all(&mut runtime);
    let main = runtime.state.main().expect("main");
    let shown = main.held_terminal();
    assert!(main.terminal("term-1").is_some(), "{shown:?}");

    runtime.update(|app, _| app.main_mut().expect("main").open_thread(&first));
    settle(&mut runtime);
    runtime.click("screen:term-1");
    settle(&mut runtime);
    let paste = Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('v'),
        mods: paste,
    });
    settle(&mut runtime);
    let asked = runtime.take_clipboard_read_requests();
    let read = asked.first().expect("the clipboard is read");
    // Another thread is opened before the system has answered.
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t2"));
    settle(&mut runtime);
    runtime.complete_clipboard_read(read.id, ClipboardContent::new("rm -r ."));
    settle(&mut runtime);
    assert_eq!(written(&runtime), 0);
    // What is pasted into it on purpose does arrive.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.terminal_paste("term-1", "ls");
    });
    settle(&mut runtime);
    assert_eq!(written(&runtime), 1);
}

/// Answers every call that waits.
fn answer_all(runtime: &mut Runtime<App>) {
    let main = runtime.state.main().expect("main");
    let Shown::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let numbers: Vec<_> = { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } => Some((*number, crate::terminal::nothing(call.method))),
            _ => None,
        })
        .collect();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        for (number, value) in numbers {
            let answer = Ok(value);
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

/// How often something was sent to a shell.
fn written(runtime: &Runtime<App>) -> usize {
    let main = runtime.state.main().expect("main");
    let Shown::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let writes = { actions.iter() }.filter(
        |action| matches!(action, Action::Call { call, .. } if call.method == "terminal.write"),
    );
    writes.count()
}

#[test]
fn what_is_said_of_a_pairing_that_was_not_kept_stays() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let store = Store::in_home(&own.path().join("home"));
    // A folder stands where the new file is written first, so the session cannot be kept.
    let stands = crate::kept_folder(&own.path().join("home")).join("sessions.json.new/x");
    std::fs::create_dir_all(stands).expect("a folder");

    let host = host_with(store, standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    let said = crate::window::toasted(&runtime);
    assert!(
        said.as_ref()
            .is_some_and(|(title, _)| title.ends_with("” was not saved")),
        "{said:?}"
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().iter().any(|one| {
        [&one.label, &one.text]
            .iter()
            .any(|said| said.as_deref().is_some_and(|said| said.contains(words)))
    })
}

const UNREAD: &str = "The saved pairing could not be read";

#[test]
fn a_file_of_pairings_that_cannot_be_read_is_said() {
    for (held, said) in [
        (None, false),
        (Some(""), true),
        (Some("{\"current\": \"a\", \"sess"), true),
    ] {
        let own = Home::new();
        let home = own.path().join("home");
        let folder = crate::kept_folder(&home);
        std::fs::create_dir_all(&folder).expect("a folder");
        if let Some(held) = held {
            std::fs::write(folder.join("sessions.json"), held).expect("a file");
        }
        let host = host_with(Store::in_home(&home), standing);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        // The session is gone on with after the first frame, and drawn in the next.
        crate::settle(&mut runtime);
        assert_eq!(says(&runtime, UNREAD), said, "{held:?}");
    }
}

#[test]
fn a_server_that_comes_after_an_unread_file_says_it_too() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let kept = own.path().join("home");
    let folder = crate::kept_folder(&kept);
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("sessions.json"), "half").expect("a file");

    let host = host_with(Store::in_home(&kept), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    let said = main_of(&runtime).notices_said();
    assert!(
        { said.iter() }.any(|(_, title, _)| title.starts_with(UNREAD)),
        "{said:?}"
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn going_back_to_a_server_keeps_its_project_filter() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (one, links) = serve_two(&tokio, &first);
    let (two, link, environment) = tokio.block_on(async {
        let server = Server::start(&second, 0).await;
        let session = server.pair().await;
        server.create_project(&second, &session).await;
        server
            .create_thread(&session, "mine", "In the filter")
            .await;
        let folder = second.path().join("other");
        std::fs::create_dir_all(&folder).expect("a folder");
        let project = serde_json::json!({
            "type": "project.create", "commandId": "command-other",
            "projectId": "project-other", "title": "Other",
            "workspaceRoot": folder.display().to_string(),
        });
        talia_native_testing::call(&session, "projects.mutate", &project).await;
        // The newest, so the first of the list, and outside the filter.
        let thread = serde_json::json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": "command-theirs", "threadId": "theirs", "projectId": "project-other",
            "title": "Outside it",
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": null,
        });
        talia_native_testing::call(&session, "orchestration.dispatchCommand", &thread).await;
        let link = server.new_pairing_url(&session).await;
        (server, link, session.environment_id)
    });
    let store = Store::in_home(&own.path().join("home"));
    store
        .keep_project_scope(&environment, &[talia_native_testing::PROJECT.to_owned()])
        .expect("kept");

    let host = host_with(store.clone(), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime).is_some()
    });
    pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link);
    // Left before its list has loaded.
    until(&mut runtime, "the second server's screen", |runtime| {
        let current = runtime.state.machines.current.as_deref();
        runtime.state.main().is_some() && current == Some(environment.as_str())
    });
    let other = { store.machines().into_iter() }
        .find(|machine| machine.environment_id != environment)
        .expect("the first server");
    runtime.update(|app, tx| app.switch_machine(&other.environment_id, tx));
    until(&mut runtime, "its list, while it is not shown", |runtime| {
        let parked = runtime.state.machines.parked(&environment);
        parked.is_some_and(|main| main.view.shell.loaded && main.view.shell.threads.len() == 2)
    });
    runtime.update(|app, tx| app.switch_machine(&environment, tx));
    until(&mut runtime, "a thread", |runtime| open(runtime).is_some());
    assert_eq!(open(&runtime), Some("mine"));
    assert_eq!(
        store.project_scope(&environment),
        [talia_native_testing::PROJECT]
    );
    drop(runtime);
    tokio.block_on(one.kill());
    tokio.block_on(two.kill());
}

/// Only a press on something that means "try again" lets the Keychain ask once more.
#[test]
fn a_switch_to_a_machine_wakes_it_and_is_no_press_on_retry_now() {
    let mut runtime = scene("environments");
    runtime.update(|app, _| app.put_aside_scripted("laptop"));
    switch_to(&mut runtime, "laptop");
    let Shown::Scripted(asked) = &main_of(&runtime).server else {
        panic!("a scene has no server");
    };
    assert!(asked.iter().any(|one| matches!(one, Action::Reach)));
    assert!(!asked.iter().any(|one| matches!(one, Action::RetryNow)));
}

/// A short break is not told, a second failed attempt is, and until it is connected nothing takes
/// that away: each look at the window begins the attempts anew.
#[test]
fn a_server_out_of_sight_that_is_not_reached_has_a_sign_that_leads_to_the_settings() {
    let mut runtime = scene("environments");
    runtime.update(|app, _| {
        app.put_aside_scripted("laptop");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "environments")
            .expect("the scene");
        fill(app);
        let main = app.scripted_aside("laptop").expect("put aside");
        main.environment = "Laptop".to_owned();
    });
    let mut stands = |connection: Connection| {
        runtime.update(move |app, _| {
            let main = app.scripted_aside("laptop").expect("put aside");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(&mut runtime);
        let all = runtime.elements();
        let sign = all
            .iter()
            .find(|one| one.key.as_deref() == Some("environments-lost"));
        sign.and_then(|one| one.accessible_name.clone())
    };
    let waiting = |failures| Connection::Waiting {
        failures,
        reason: "gone".into(),
    };
    assert_eq!(stands(Connection::Connected { failures: 0 }), None);
    assert_eq!(stands(waiting(1)), None);
    let words = Some("Not connected: Laptop".to_owned());
    assert_eq!(stands(waiting(2)), words);
    assert_eq!(stands(Connection::Connecting { failures: 0 }), words);
    assert_eq!(stands(waiting(1)), words);
    assert_eq!(stands(Connection::Connected { failures: 0 }), None);
    let blocked = Connection::Blocked {
        reason: "no".into(),
        way_out: WayOut::Pair,
    };
    assert_eq!(stands(blocked), words);
    runtime.click("environments-lost");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Environments));
    // The page begins with its map.
    environments(&mut runtime);
    // It has a screen, so there is nothing to open: it is paired again, or tried again.
    assert!(runtime.find("machine-show:laptop").is_none());
    assert!(runtime.find("machine-pair:laptop").is_some());
    assert!(runtime.find("machine-reconnect:laptop").is_none());
    runtime.update(|app, _| {
        let main = app.scripted_aside("laptop").expect("put aside");
        let mut view = main.view.clone();
        view.connection = Connection::Blocked {
            reason: "another version".into(),
            way_out: WayOut::None,
        };
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(runtime.find("machine-pair:laptop").is_none());
    runtime.click("machine-reconnect:laptop");
    settle(&mut runtime);
    let main = runtime.state.machines.parked("laptop").expect("put aside");
    let Shown::Scripted(asked) = &main.server else {
        panic!("a scene has no server");
    };
    assert!(asked.iter().any(|one| matches!(one, Action::RetryNow)));

    // What is about one machine is reached without going to it.
    runtime.update(|app, _| app.open_settings_of("laptop", Page::Access));
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.settings_page(), Some(Page::Access));
    assert_eq!(main.settings_about(), Some("laptop"));
    assert!(runtime.find("settings-for").is_some());
}

/// It has its banner there.
#[test]
fn a_server_on_the_window_that_is_not_reached_is_not_named_in_the_sidebar() {
    let runtime = scene("two-servers-away");
    assert!(runtime.find("retry").is_some(), "the banner of its pane");
    assert!(runtime.find("environments-lost").is_none());
}

#[test]
fn a_saved_server_s_row_is_pinned_by_the_pin_keys() {
    let mut runtime = scene("environments");
    environments(&mut runtime);
    runtime.update(|_, tx| tx.focus("machine-pin:laptop".to_owned(), true));
    settle(&mut runtime);
    let mut keys = rune::KeyEvent::from(rune::Key::Text("p".into()));
    keys.mods = rune::Mods {
        shift: true,
        ..crate::keyboard::primary()
    };
    runtime.key(keys);
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(main.machine_pinned("laptop"));
}

#[test]
fn a_saved_server_s_pin_is_reached_by_keyboard() {
    let mut runtime = scene("environments");
    environments(&mut runtime);
    runtime.update(|_, tx| tx.focus("machine-pin:laptop".to_owned(), true));
    settle(&mut runtime);
    // Space presses a button here; Return goes to a window's default button.
    let space = rune::KeyEvent::from(rune::Key::Text(" ".into()));
    runtime.key(space.clone());
    runtime.key_up(space);
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(main.machine_pinned("laptop"));
}

/// What the server says it is called.
fn named(runtime: &mut Runtime<App>, label: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut config = main.server_config().value().clone();
        config["environment"]["label"] = label.into();
        main.set_config(&config);
    });
    settle(runtime);
}

fn can_save(runtime: &Runtime<App>) -> bool {
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.path.ends_with("rename-save"));
    !found.expect("Save").disabled
}

fn write_name(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("rename-name");
    runtime.key(KeyEvent::from(Key::End));
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn an_environment_is_renamed_and_the_app_says_the_new_name() {
    let mut runtime = scene("rename-environment");
    // Nothing was typed: there is nothing to save.
    assert!(!can_save(&runtime));
    write_name(&mut runtime, " two");
    assert!(can_save(&runtime));
    runtime.click("rename-save");
    settle(&mut runtime);
    let asked = calls(&runtime, "server.updateSettings");
    let (number, payload) = asked.last().expect("asked").clone();
    assert_eq!(
        payload,
        json!({"patch": {"environmentName": "Workshop two"}})
    );
    // Until the server has answered, the dialog stands and Save waits.
    assert!(!can_save(&runtime));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let answer = Ok(json!({"environmentName": "Workshop two"}));
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(runtime.find("rename-question").is_none());
    named(&mut runtime, "Workshop two");
    assert_eq!(main_of(&runtime).environment, "Workshop two");
    environments(&mut runtime);
    let elements = runtime.elements();
    let row = (elements.iter()).find(|one| one.path.ends_with("machine-more:workshop"));
    let label = row.and_then(|one| one.label.clone());
    assert_eq!(label.as_deref(), Some("More actions for Workshop two"));
}

#[test]
fn a_name_that_was_not_typed_follows_a_rename_made_elsewhere() {
    let mut runtime = scene("rename-environment");
    named(&mut runtime, "Elsewhere");
    // What was drawn is the new name, and there is nothing to save.
    assert!(!can_save(&runtime));
    write_name(&mut runtime, " two");
    runtime.click("rename-save");
    settle(&mut runtime);
    let asked = calls(&runtime, "server.updateSettings");
    let patch = json!({"patch": {"environmentName": "Elsewhere two"}});
    assert_eq!(asked.last().expect("asked").1, patch);
}

#[test]
fn a_refused_name_stays_in_the_dialog_and_cancel_closes_it() {
    let mut runtime = scene("rename-environment");
    write_name(&mut runtime, "!");
    runtime.click("rename-save");
    settle(&mut runtime);
    let asked = calls(&runtime, "server.updateSettings");
    let number = asked.last().expect("asked").0;
    runtime.update(|app, _| {
        let refusal = Refusal {
            tag: "ServerSettingsError".to_owned(),
            text: "No.".to_owned(),
        };
        let answer = Err(refusal);
        let main = app.main_mut().expect("main");
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(runtime.find("rename-note").is_some());
    assert!(can_save(&runtime));
    runtime.click("rename-cancel");
    settle(&mut runtime);
    assert!(runtime.find("rename-question").is_none());
}

#[test]
fn a_server_that_takes_no_name_and_one_not_connected_say_why() {
    let mut runtime = scene("environments");
    environments(&mut runtime);
    in_row_menu(&mut runtime, "machine-rename:workshop");
    settle(&mut runtime);
    assert!(runtime.find("rename-note").is_some());
    assert!(!can_save(&runtime));
    runtime.click("rename-cancel");
    settle(&mut runtime);
    in_row_menu(&mut runtime, "machine-rename:laptop");
    settle(&mut runtime);
    assert!(runtime.find("rename-note").is_some());
    assert!(!can_save(&runtime));
}

/// "This machine" is said of the server whose data is here, and of no other: an address of this
/// computer may be a forwarded one.
#[test]
fn this_machine_is_said_only_of_the_server_whose_data_is_here() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (_a, link_a) = crate::one_list::serve(&tokio, &first, "one", "First thread");
    let (_b, link_b) = crate::one_list::serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = crate::one_list::pair_both(&store, &link_a, &link_b);
    // The servers of a test have their data on this machine. Without its own id beside it, the
    // first one's is not taken for this machine's; both are reached at an address of this one.
    std::fs::remove_file(first.path().join("base/userdata/environment-id")).expect("the id");

    let mut runtime = crate::one_list::started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        runtime.find("one/card").is_some() && runtime.find("two/card").is_some()
    });
    // The filter is at the foot of the list of projects.
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("machines-filter");
    settle(&mut runtime);
    let elements = runtime.elements();
    let said = |id: &str| {
        let line = format!("machine:{id}");
        let found = elements
            .iter()
            .find(|one| one.key.as_deref() == Some(&line));
        let path = &found.expect("its line").path;
        let mut inside = elements.iter().filter(|one| one.path.starts_with(path));
        inside.any(|one| one.text.as_deref() == Some("This machine"))
    };
    assert_eq!((said(&id_a), said(&id_b)), (false, true));
}
