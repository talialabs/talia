//! A file in the panel: pictures and rendered Markdown.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::time::Duration;

use base64::Engine as _;
use rune::{
    CloseResponse, Env, Key, KeyEvent, QuitReason, QuitResponse, Runtime, Shell, WheelEvent,
};
use serde_json::{Value, json};
use talia_native::app::file_tools::Picture;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, close_requested, quit_requested};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools::Views;
use talia_native_client::file_tools::sqlite::{LARGE_BYTES, MAX_BYTES};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::sign_in::click;
use crate::workflows::{answered, calls, editing, write_more};
use crate::{FRAME, enter, enter_text, scene, scene_in, settle};

fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

fn says(runtime: &Runtime<App>, label: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| {
        one.label.as_deref() == Some(label) || one.accessible_name.as_deref() == Some(label)
    })
}

fn zoom(runtime: &Runtime<App>, path: &str) -> Option<f32> {
    match main_of(runtime).file_picture(path) {
        Some(Picture::Ready(shown)) => Some(shown.scale()),
        _ => None,
    }
}

#[test]
fn a_picture_is_fitted_and_zoomed() {
    let path = "shots/lantern.png";
    let mut runtime = scene("file-picture");
    assert!(says(&runtime, "640 \u{d7} 400"));
    // The panel is narrower than the picture, so it is fitted.
    let fitted = zoom(&runtime, path).expect("a picture");
    assert!(fitted < 1.0, "{fitted}");
    runtime.click("zoom-in");
    settle(&mut runtime);
    let larger = zoom(&runtime, path).expect("a picture");
    assert!((larger - fitted * 1.25).abs() < 0.001, "{fitted} {larger}");
    runtime.click("zoom-actual");
    settle(&mut runtime);
    assert_eq!(zoom(&runtime, path), Some(1.0));
    assert!(says(&runtime, "100%"));
    runtime.click("zoom-fit");
    settle(&mut runtime);
    assert_eq!(zoom(&runtime, path), Some(fitted));
}

#[test]
fn a_drawing_is_shown_at_its_own_size_and_a_broken_file_says_so() {
    let mut runtime = scene("tools");
    let drawing = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#0a0"/></svg>"##;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("art/mark.svg".to_owned()));
        main.keep_file_picture_of("art/mark.svg", drawing);
    });
    settle(&mut runtime);
    assert!(says(&runtime, "100 \u{d7} 50"));
    // Smaller than the panel: not enlarged.
    assert_eq!(zoom(&runtime, "art/mark.svg"), Some(1.0));

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("art/broken.png".to_owned()));
        main.keep_file_picture_of("art/broken.png", b"not a picture");
    });
    settle(&mut runtime);
    assert!(says(
        &runtime,
        "Couldn't load this image: The file cannot be shown as an image."
    ));
    assert!(
        runtime.find("picture-again").is_none(),
        "it would be the same"
    );
}

#[test]
fn markdown_is_shown_as_source_or_as_a_page() {
    let path = "docs/lamp.md";
    let mut runtime = scene("file-markdown");
    assert!(main_of(&runtime).renders_markdown(path));
    assert!(runtime.find("rendered").is_some());
    assert!(runtime.find("lines").is_none());
    runtime.click("view-source");
    settle(&mut runtime);
    assert!(runtime.find("editor").is_some());
    assert!(!main_of(&runtime).renders_markdown(path));
    runtime.click("view-rendered");
    settle(&mut runtime);
    assert!(runtime.find("rendered").is_some());
    // A link to a line shows the source until the page is asked for again.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.open_link("docs/lamp.md:3"));
    });
    settle(&mut runtime);
    assert!(!main_of(&runtime).renders_markdown(path));
}

#[test]
fn a_page_starts_from_its_own_folder_and_hides_its_front_matter() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(folder.join("docs/art")).expect("the project's folders");
    std::fs::write(
        folder.join("docs/art/mark.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#0a0"/></svg>"##,
    )
    .expect("a drawing");
    std::fs::write(
        folder.join("docs/lamp.md"),
        "---\ntitle: hidden\n---\n\n![The mark](art/mark.svg)\n\n[the other](other.md)\n",
    )
    .expect("a page");
    std::fs::write(folder.join("docs/other.md"), "# Other\n").expect("a second page");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    store
        .keep_file_views(Views {
            markdown: true,
            table: true,
            page: true,
            notebook: true,
        })
        .expect("the choice");
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("docs/lamp.md".to_owned()));
    });
    let words = "![The mark](art/mark.svg)";
    until(&mut runtime, "the picture of the page", |runtime| {
        let pictures = main_of(runtime).page_pictures("docs/lamp.md", words);
        pictures
            .get("art/mark.svg")
            .is_some_and(rune::Image::is_ready)
    });
    assert!(runtime.find("rendered").is_some());
    assert!(says(&runtime, "The mark"));
    let elements = runtime.elements();
    let front_matter = { elements.iter() }.any(|one| {
        one.text
            .as_deref()
            .is_some_and(|text| text.contains("hidden"))
    });
    assert!(!front_matter);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.open_file_link("other.md", "docs/lamp.md"));
    });
    until(&mut runtime, "the linked page", |runtime| {
        matches!(main_of(runtime).surface(), Some(Surface::File(path)) if path == "docs/other.md")
            && says(runtime, "Other")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_picture_and_a_page_come_from_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    std::fs::write(
        folder.join("mark.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#0a0"/></svg>"##,
    )
    .expect("a drawing");
    std::fs::write(folder.join("notes.md"), "# Notes\n").expect("a page");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("mark.svg".to_owned()));
    });
    until(&mut runtime, "the picture", |runtime| {
        runtime.find("picture").is_some()
    });
    assert!(says(&runtime, "100 \u{d7} 50"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("notes.md".to_owned()));
    });
    until(&mut runtime, "the switch", |runtime| {
        runtime.find("view-rendered").is_some() && runtime.find("editor").is_some()
    });
    runtime.click("view-rendered");
    until(&mut runtime, "the page", |runtime| {
        runtime.find("rendered").is_some()
    });
    // The choice holds for the next start.
    assert!(store.file_views().markdown);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A letter is in the field with the next frame.
fn typed(runtime: &mut Runtime<App>, letter: &str) {
    runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    settle(runtime);
}

#[test]
fn a_file_is_edited_on_the_disk_and_a_change_made_meanwhile_is_asked_about() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    let file = folder.join("notes.txt");
    // A byte order mark, Windows line breaks and no break at the end.
    std::fs::write(&file, "\u{feff}one\r\ntwo").expect("a file");
    let disk = || std::fs::read_to_string(&file).expect("the file");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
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
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    let open = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_surface(Surface::File("notes.txt".to_owned()));
        });
        until(runtime, "the editor", |runtime| {
            runtime.find("editor").is_some()
        });
        runtime.click("editor");
    };
    let caret = |runtime: &mut Runtime<App>, at: usize| {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let edit = main.file_editor_mut("notes.txt").expect("the editor");
            (edit.anchor, edit.focus) = (at, at);
        });
    };
    open(&mut runtime);
    caret(&mut runtime, 0);
    typed(&mut runtime, "X");
    assert!(says(&runtime, "Not saved yet"));
    until(&mut runtime, "the write", |_| {
        disk() == "\u{feff}Xone\r\ntwo"
    });
    until(&mut runtime, "the mark going", |runtime| {
        !says(runtime, "Not saved yet")
    });

    // An agent writes the file, and the person types on.
    std::fs::write(&file, "agent\n").expect("a change");
    typed(&mut runtime, "Y");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("conflict").is_some()
    });
    assert_eq!(disk(), "agent\n");
    runtime.click("keep-mine");
    until(&mut runtime, "mine on the disk", |_| {
        disk() == "XYone\r\ntwo"
    });

    std::fs::write(&file, "agent again\n").expect("a change");
    runtime.click("editor");
    typed(&mut runtime, "Z");
    until(&mut runtime, "the question again", |runtime| {
        runtime.find("conflict").is_some()
    });
    runtime.click("take-theirs");
    until(&mut runtime, "their text", |runtime| {
        let editing = main_of(runtime).editing("notes.txt");
        editing.is_some_and(|one| one.edit.text == "agent again\n" && !one.is_unsaved())
    });
    assert_eq!(disk(), "agent again\n");

    // Closing the tab writes what waits.
    runtime.click("editor");
    caret(&mut runtime, 0);
    typed(&mut runtime, "W");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let id = Surface::File("notes.txt".to_owned()).id();
        main.close_surface(&id);
    });
    until(&mut runtime, "the write on closing", |_| {
        disk() == "Wagent again\n"
    });

    // What is typed while the server is away is written when it is back.
    open(&mut runtime);
    caret(&mut runtime, 0);
    let port = server.port();
    tokio.block_on(server.kill());
    typed(&mut runtime, "Q");
    for _ in 0..100 {
        runtime.frame(FRAME);
    }
    assert_eq!(disk(), "Wagent again\n");
    let server = tokio.block_on(Server::start(&home, port));
    until(&mut runtime, "the write after all", |_| {
        disk() == "QWagent again\n"
    });

    // A quit writes what was just typed before it goes.
    until(&mut runtime, "the mark going", |runtime| {
        !says(runtime, "Not saved yet")
    });
    runtime.click("editor");
    caret(&mut runtime, 0);
    typed(&mut runtime, "K");
    let asked = runtime.request_quit(QuitReason::User);
    assert!(matches!(asked, QuitResponse::Defer));
    until(&mut runtime, "the write on quitting", |_| {
        disk() == "KQWagent again\n"
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Presses the box of the task that says `label`.
fn press_box(runtime: &mut Runtime<App>, label: &str) {
    let rect = { runtime.elements().into_iter() }
        .find(|one| one.role == "checkbox" && one.label.as_deref() == Some(label))
        .map(|one| one.rect)
        .unwrap_or_else(|| panic!("no box of {label}"));
    let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

#[test]
fn a_box_of_the_page_is_ticked_on_the_disk_and_a_table_follows_the_file() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    let file = folder.join("move.md");
    std::fs::write(&file, "\u{feff}- [ ] one \u{e9}\r\n- [x] two\r\n").expect("a page");
    let disk = || std::fs::read_to_string(&file).expect("the file");
    std::fs::write(folder.join("parts.csv"), "part,count\nlens,1\n").expect("a table");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    store
        .keep_file_views(Views {
            markdown: true,
            table: true,
            page: true,
            notebook: true,
        })
        .expect("the choice");
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    let show = |runtime: &mut Runtime<App>, path: &'static str| {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_surface(Surface::File(path.to_owned()));
        });
    };
    show(&mut runtime, "move.md");
    until(&mut runtime, "the page", |runtime| {
        runtime.elements().iter().any(|one| one.role == "checkbox")
    });
    press_box(&mut runtime, "two");
    until(&mut runtime, "the box on the disk", |_| {
        disk() == "\u{feff}- [ ] one \u{e9}\r\n- [ ] two\r\n"
    });
    press_box(&mut runtime, "one \u{e9}");
    until(&mut runtime, "the other box", |_| {
        disk() == "\u{feff}- [x] one \u{e9}\r\n- [ ] two\r\n"
    });

    // An agent writes the page, and the person ticks on: nothing is written over it.
    until(&mut runtime, "the mark going", |runtime| {
        !says(runtime, "Not saved yet")
    });
    std::fs::write(&file, "- [ ] agent\n").expect("a change");
    press_box(&mut runtime, "two");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("conflict").is_some()
    });
    assert_eq!(disk(), "- [ ] agent\n");

    show(&mut runtime, "parts.csv");
    until(&mut runtime, "the table", |runtime| says(runtime, "lens"));
    assert!(says(&runtime, "count"));
    runtime.click("view-source");
    settle(&mut runtime);
    assert!(runtime.find("editor").is_some());
    assert!(!main_of(&runtime).renders_table("parts.csv"));
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_wide_table_draws_the_columns_that_are_scrolled_to() {
    let mut runtime = scene("file-table-wide");
    let (x, y) = runtime.find("file-table").expect("the table");
    let columns = |runtime: &Runtime<App>| main_of(runtime).table_place().0;
    assert_eq!(columns(&runtime), 0);
    runtime.wheel_event(WheelEvent::new(-100_000.0, 0.0).at(x, y));
    settle(&mut runtime);
    assert!(columns(&runtime) > 30, "{}", columns(&runtime));
    // The last column of the first row of numbers: 39 times 1.
    assert!(says(&runtime, "39"));
}

/// A workflow definition and a file that cannot be written, each with something unsaved.
fn two_drafts() -> Runtime<App> {
    let (mut runtime, _) = editing();
    write_more(&mut runtime, "x");
    let path = "notes.txt";
    let read = |runtime: &mut Runtime<App>, contents: &str| {
        let (number, _) = calls(runtime, "projects.readFile").pop().expect("a read");
        let answer = json!({
            "relativePath": path, "contents": contents,
            "byteLength": contents.len(), "truncated": false,
        });
        answered(runtime, number, answer);
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        // The workflows are a tab of their own: a file is opened beside a conversation.
        main.back_from_page();
        assert!(main.thread_id().is_some());
        main.open_surface(Surface::File(path.to_owned()));
    });
    settle(&mut runtime);
    read(&mut runtime, "one\n");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.file_editor_mut(path).expect("the editor").text = "mine\n".to_owned();
        main.write_file_now(path);
    });
    // An agent has written the file, so the write is not made.
    read(&mut runtime, "agent\n");
    runtime
}

#[test]
fn leaving_asks_about_a_draft_and_then_about_a_file_that_is_not_written() {
    for closing in [false, true] {
        let leave = |runtime: &mut Runtime<App>| {
            let mut deferred = false;
            runtime.update(|app, tx| {
                deferred = if closing {
                    close_requested(app, tx) == CloseResponse::Defer
                } else {
                    quit_requested(app, tx) == QuitResponse::Defer
                };
            });
            settle(runtime);
            assert!(deferred, "closing: {closing}");
        };
        let gone = if closing { Shell::Close } else { Shell::Quit };
        let (first, second) = if closing {
            ("Close without saving?", "Close and lose changes?")
        } else {
            ("Quit without saving?", "Quit and lose changes?")
        };
        let mut runtime = two_drafts();
        runtime.take_shell_request();
        let press = |runtime: &mut Runtime<App>, key: &str| {
            runtime.click(key);
            settle(runtime);
        };

        // No to the first: nothing more is asked.
        leave(&mut runtime);
        assert!(says(&runtime, first) && !says(&runtime, second));
        press(&mut runtime, "parting-no");
        assert!(!says(&runtime, first) && !says(&runtime, second));
        assert_eq!(runtime.take_shell_request(), None);

        // Yes, then no.
        leave(&mut runtime);
        runtime.frame(1.0);
        press(&mut runtime, "parting-yes");
        assert!(says(&runtime, second), "closing: {closing}");
        assert_eq!(runtime.take_shell_request(), None);
        // It comes by itself, and is not answered at once.
        press(&mut runtime, "quit-stay");
        assert!(says(&runtime, second));
        runtime.frame(1.0);
        press(&mut runtime, "quit-stay");
        assert!(!says(&runtime, second));
        assert_eq!(runtime.take_shell_request(), None);

        // A press that is too early to be heard does not give the keyboard to what loses them.
        leave(&mut runtime);
        runtime.frame(1.0);
        press(&mut runtime, "parting-yes");
        press(&mut runtime, "quit-lose");
        assert!(says(&runtime, second));
        runtime.frame(1.0);
        for key in ["o", "k", " "] {
            runtime.key(KeyEvent::from(Key::Text(key.into())));
            settle(&mut runtime);
        }
        assert!(!says(&runtime, second), "the space says no");
        assert_eq!(runtime.take_shell_request(), None);

        // Yes to both.
        leave(&mut runtime);
        runtime.frame(1.0);
        press(&mut runtime, "parting-yes");
        // Not as the second press of a double one, whose first said yes to the question before.
        runtime.frame(1.0);
        runtime.click("quit-lose");
        assert_eq!(runtime.take_shell_request(), Some(gone));
    }
}

#[test]
fn the_server_takes_the_hash_that_is_sent_and_refuses_a_file_that_changed_after_the_read() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    let file = folder.join("notes.txt");
    std::fs::write(&file, "\u{feff}one\r\ntwo\r\n").expect("a file");
    let disk = || std::fs::read_to_string(&file).expect("the file");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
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
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("notes.txt".to_owned()));
    });
    until(&mut runtime, "the editor", |runtime| {
        runtime.find("editor").is_some()
    });
    runtime.click("editor");
    let type_at_the_start = |runtime: &mut Runtime<App>, letter: &str| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let edit = main.file_editor_mut("notes.txt").expect("the editor");
            (edit.anchor, edit.focus) = (0, 0);
        });
        typed(runtime, letter);
    };
    let editing = |runtime: &Runtime<App>| {
        let editing = main_of(runtime).editing("notes.txt").expect("the editor");
        (editing.edit.text.clone(), editing.server_refusals())
    };

    // An ordinary save goes through: the server makes the same hash of what was read.
    type_at_the_start(&mut runtime, "X");
    until(&mut runtime, "the write", |runtime| {
        disk() == "\u{feff}Xone\r\ntwo\r\n" && !says(runtime, "Not saved yet")
    });
    assert_eq!(editing(&runtime).1, 0);

    // The file changes after the app has read it and before it writes: no frame is drawn, so
    // the answer to the read waits while the disk is written.
    let change_under_the_write = |runtime: &mut Runtime<App>, theirs: &str| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.write_file_now("notes.txt");
        });
        std::thread::sleep(Duration::from_secs(1));
        std::fs::write(&file, theirs).expect("a change");
        until(runtime, "the question", |runtime| {
            runtime.find("conflict").is_some()
        });
    };
    type_at_the_start(&mut runtime, "Y");
    change_under_the_write(&mut runtime, "agent\r\n");
    assert_eq!(disk(), "agent\r\n");
    assert_eq!(editing(&runtime), ("YXone\ntwo\n".to_owned(), 1));
    assert!(says(&runtime, "The file\u{2019}s: agent"));
    assert!(says(&runtime, "Yours: YXone"));
    runtime.click("keep-mine");
    // The agent's file has no byte order mark, and the server keeps what the file has.
    until(&mut runtime, "mine on the disk", |runtime| {
        disk() == "YXone\r\ntwo\r\n" && !says(runtime, "Not saved yet")
    });

    runtime.click("editor");
    type_at_the_start(&mut runtime, "Z");
    change_under_the_write(&mut runtime, "agent again\n");
    assert_eq!(editing(&runtime), ("ZYXone\ntwo\n".to_owned(), 2));
    runtime.click("take-theirs");
    until(&mut runtime, "their text", |runtime| {
        editing(runtime).0 == "agent again\n" && !says(runtime, "Not saved yet")
    });
    assert_eq!(disk(), "agent again\n");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_file_is_only_read_by_a_session_that_may_not_write_files() {
    let mut runtime = scene("file-open");
    let asked = talia_native::usage_scenes::sessions_asked(main_of(&runtime));
    let session = json!({"authenticated": true, "scopes": ["filesystem:read"]});
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        for number in asked {
            let file = Ok(talia_native_client::attached::File {
                bytes: session.to_string().into_bytes().into(),
                decoded: None,
            });
            main.heard(talia_native_client::Event::Fetched { number, file });
        }
    });
    settle(&mut runtime);
    let text = |runtime: &Runtime<App>| {
        let editing = main_of(runtime)
            .editing("src/signal.rs")
            .expect("the editor");
        editing.edit.text.clone()
    };
    let before = text(&runtime);
    runtime.click("editor");
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    settle(&mut runtime);
    assert_eq!(text(&runtime), before);
    assert!(says(
        &runtime,
        "Read-only connection. Unsaved edits are kept until write access returns."
    ));
    // A comment on its lines is not the file, and is written as ever.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.start_file_comment("src/signal.rs", 4, 5);
    });
    settle(&mut runtime);
    click(&mut runtime, "diff-comment");
    enter_text(&mut runtime, "Why?");
    let writing = main_of(&runtime).writing_line_comment().expect("a comment");
    assert_eq!(&*writing.text.text, "Why?");
}

#[test]
fn a_notebook_is_shown_as_its_cells_and_its_source_on_request() {
    let mut runtime = scene("file-notebook");
    assert!(says(&runtime, "Cell 1"));
    assert!(says(&runtime, "Cell 20"));
    // The picture of an output is there, and one too large to decode is said to be.
    assert!(says(&runtime, "Cell 2 output"));
    // A link of a Markdown cell is only its words.
    assert!(runtime.find("https://example.com/tides").is_none());
    assert!(
        (runtime.elements().iter())
            .any(|one| one.text.as_deref() == Some("This picture cannot be shown."))
    );
    assert!(!says(&runtime, "Cell 21"));
    // The button stands below the last of them.
    let (x, y) = runtime
        .find("Cell 1")
        .or_else(|| runtime.find("notebook"))
        .expect("it");
    runtime.wheel(x, y, -6000.0);
    settle(&mut runtime);
    runtime.click("notebook-more");
    settle(&mut runtime);
    assert!(says(&runtime, "Cell 22"));
    assert!(runtime.find("notebook-more").is_none());
    runtime.click("view-source");
    settle(&mut runtime);
    assert!(runtime.find("notebook").is_none());
    runtime.click("view-rendered");
    settle(&mut runtime);
    assert!(says(&runtime, "Cell 1"));
}

#[test]
fn a_large_file_is_shown_and_copied_whole() {
    let runtime = scene("file-large");
    let main = main_of(&runtime);
    let path = "logs/foghorn.log";
    assert!(
        main.whole_file(path)
            .is_some_and(|text| text.contains("0012 the"))
    );
    let shown =
        |words: &str| (runtime.elements().iter()).any(|one| one.text.as_deref() == Some(words));
    assert!(shown("0012 the horn sounded"), "the last line of the whole");
    assert!(!shown("The file is large. Only its beginning is shown."));
    assert!(runtime.find("file-copy").is_some());
    // It is still not written to: the editor holds no part of it.
    assert!(main.editing(path).is_none());
}

#[test]
fn a_line_too_long_to_list_leaves_the_beginning_and_is_still_copied() {
    let runtime = scene("file-large-line");
    let main = main_of(&runtime);
    let path = "logs/foghorn.log";
    assert!(
        main.whole_file(path)
            .is_some_and(|text| text.len() == 1_100_000)
    );
    assert!((runtime.elements().iter()).any(|one| {
        one.text.as_deref() == Some("The file is large. Only its beginning is shown.")
    }));
}

#[test]
fn a_rest_that_does_not_arrive_is_said_to_be_missing() {
    let runtime = scene("file-large-broken");
    assert!((runtime.elements().iter()).any(|one| {
        {
            let said = one.text.as_deref().unwrap_or_default();
            said.starts_with("Couldn't load the rest of this file")
        }
    }));
    assert!(main_of(&runtime).whole_file("logs/foghorn.log").is_none());
}

#[test]
fn a_rest_that_did_not_arrive_is_asked_for_after_pauses_and_then_on_refresh_only() {
    static CLOCK: AtomicI64 = AtomicI64::new(scenes::NOW);
    let mut runtime = scene_in("file-large-broken", (1360.0, 860.0), || CLOCK.load(SeqCst));
    let asked = |runtime: &Runtime<App>| {
        let talia_native::app::Server::Scripted(actions) = &main_of(runtime).server else {
            panic!("a scripted server");
        };
        let calls = actions.iter().filter_map(|action| match action {
            Action::Call { number, call }
                if call.method == "assets.createUrl"
                    && call.payload["resource"]["path"] == "logs/foghorn.log" =>
            {
                Some(*number)
            }
            _ => None,
        });
        calls.collect::<Vec<u64>>()
    };
    let pass = |runtime: &mut Runtime<App>, millis: i64| {
        CLOCK.fetch_add(millis, SeqCst);
        settle(runtime);
    };
    // The line breaks again on the last request.
    let breaks = |runtime: &mut Runtime<App>| {
        let number = *asked(runtime).last().expect("a request");
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Answered {
                number,
                answer: Err(Refusal {
                    tag: NOT_REACHED.to_owned(),
                    text: String::new(),
                }),
            });
        });
        settle(runtime);
    };
    let first = asked(&runtime).len();
    pass(&mut runtime, 0);
    pass(&mut runtime, 4_000);
    assert_eq!(asked(&runtime).len(), first, "not before 5 s");
    pass(&mut runtime, 1_000);
    assert_eq!(asked(&runtime).len(), first + 1, "after 5 s");
    breaks(&mut runtime);
    pass(&mut runtime, 29_000);
    assert_eq!(asked(&runtime).len(), first + 1, "not before 30 s");
    pass(&mut runtime, 1_000);
    assert_eq!(asked(&runtime).len(), first + 2, "after 30 s");
    breaks(&mut runtime);
    pass(&mut runtime, 3_600_000);
    assert_eq!(
        asked(&runtime).len(),
        first + 2,
        "never by itself after that"
    );
    // "Refresh" reads the file again, and with it asks for the rest.
    runtime.update(|app, _| app.main_mut().expect("the main screen").refresh_files());
    settle(&mut runtime);
    let read = crate::sign_in::asked(&runtime, "projects.readFile").0;
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = json!({"relativePath": "logs/foghorn.log", "contents": "0001\n",
            "byteLength": 2_000_000, "truncated": true});
        main.heard(Event::Answered {
            number: read,
            answer: Ok(answer),
        });
    });
    settle(&mut runtime);
    assert_eq!(asked(&runtime).len(), first + 3, "after Refresh");
    // Without a line the tries are used up without being sent: the server's return brings one.
    breaks(&mut runtime);
    pass(&mut runtime, 0);
    pass(&mut runtime, 5_000);
    breaks(&mut runtime);
    pass(&mut runtime, 30_000);
    breaks(&mut runtime);
    let before = asked(&runtime).len();
    let shows = |runtime: &mut Runtime<App>, connection: Connection| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    };
    shows(&mut runtime, Connection::Connecting { failures: 1 });
    shows(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(asked(&runtime).len(), before + 1, "after the return");
}

#[test]
fn an_archive_lists_its_folders_and_opens_a_file_of_them() {
    let mut runtime = scene("file-archive");
    assert!(says(&runtime, "notes"));
    assert!(says(&runtime, "lamp.png"));
    runtime.click("entry:notes");
    settle(&mut runtime);
    assert!(says(&runtime, "tides.txt"));
    assert!(!says(&runtime, "lamp.png"));
    runtime.click("entry:tides.txt");
    settle(&mut runtime);
    assert!(says(
        &runtime,
        "0001 high water at four, says tide@example.com"
    ));
    runtime.click("archive-back");
    settle(&mut runtime);
    assert!(says(&runtime, "tides.txt"));
    runtime.click("archive-back");
    settle(&mut runtime);
    runtime.click("entry:lamp.bin");
    settle(&mut runtime);
    assert!((runtime.elements().iter()).any(|one| one.text.as_deref()
        == Some("Only UTF-8 text and images can be opened inside an archive.")));
}

#[test]
fn an_archive_that_did_not_arrive_is_asked_for_again_on_a_press_only() {
    let mut runtime = scene("file-archive");
    // Left and opened again, it is read anew.
    let ask = |runtime: &mut Runtime<App>, path: &str| {
        let path = path.to_owned();
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_surface(Surface::File(path));
        });
        settle(runtime);
    };
    ask(&mut runtime, "notes/tides.md");
    let before = calls(&runtime, "assets.createUrl").len();
    ask(&mut runtime, "data/harbour.zip");
    let asked = calls(&runtime, "assets.createUrl");
    assert_eq!(asked.len(), before + 1);
    let number = asked.last().expect("a request").0;
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: String::new(),
            }),
        });
    });
    settle(&mut runtime);
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "assets.createUrl").len(), before + 1);
    runtime.click("archive-again");
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "assets.createUrl").len(), before + 2);
}

#[test]
fn refresh_reads_an_archive_again_and_it_can_still_be_saved() {
    let mut runtime = scene("file-archive");
    assert!(runtime.find("file-save").is_some());
    let before = calls(&runtime, "assets.createUrl").len();
    runtime.update(|app, _| app.main_mut().expect("the main screen").refresh_files());
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "assets.createUrl").len(), before + 1);
}

#[test]
fn a_font_file_shows_a_sample_and_bytes_that_are_none_say_so() {
    let runtime = scene("file-font");
    assert!(says(&runtime, "Font preview"));
    let runtime = scene("file-font-damaged");
    assert!(!says(&runtime, "Font preview"));
    assert!((runtime.elements().iter()).any(|one| one.text.as_deref()
        == Some("The font is damaged or unsupported. Save it to open in another app.")));
}

#[test]
fn a_font_longer_than_the_app_reads_is_told_the_limit() {
    let mut runtime = scene("file-font");
    let before = calls(&runtime, "assets.createUrl").len();
    runtime.update(|app, _| app.main_mut().expect("the main screen").refresh_files());
    settle(&mut runtime);
    let number = calls(&runtime, "assets.createUrl")[before].0;
    let url = json!({"relativeUrl": "/api/assets/token/lamp.ttf", "expiresAt": 1});
    answered(&mut runtime, number, url);
    let number = last_fetch(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let file = Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "length limit exceeded".to_owned(),
        });
        main.heard(Event::Fetched { number, file });
    });
    settle(&mut runtime);
    assert!((runtime.elements().iter()).any(|one| one.text.as_deref()
        == Some("Font previews are limited to 10 MB. Save it to open in another app.")));
}

/// A font of a few hundred bytes in which every letter is one glyph of 60000 points: flags that
/// repeat say that they all stand where they begin.
fn a_font_of_huge_letters() -> Vec<u8> {
    const POINTS: u16 = 60_000;
    let be = |words: &[u16]| -> Vec<u8> { words.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let mut head = vec![0u8; 54];
    head[..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    let mut hhea = vec![0u8; 36];
    hhea[1] = 1;
    hhea[34..].copy_from_slice(&2u16.to_be_bytes());
    let mut maxp = vec![0u8; 32];
    maxp[..6].copy_from_slice(&[0, 1, 0, 0, 0, 2]);
    // A group of one glyph for each letter of ASCII.
    let mut cmap = be(&[0, 1, 3, 10, 0, 12, 12, 0]);
    let groups = 0x7e - 0x20 + 1u32;
    for four in [16 + 12 * groups, 0, groups] {
        cmap.extend(four.to_be_bytes());
    }
    for letter in 0x20..=0x7eu32 {
        for four in [letter, letter, 1] {
            cmap.extend(four.to_be_bytes());
        }
    }
    // One contour, no box, no instructions; on the curve, both as before (0x31), repeated.
    let mut glyf = be(&[1, 0, 0, 0, 0, POINTS - 1, 0]);
    let mut left = usize::from(POINTS);
    while left > 0 {
        let run = left.min(256);
        glyf.extend([0x39, (run - 1) as u8]);
        left -= run;
    }
    glyf.resize(glyf.len().next_multiple_of(2), 0);
    let loca = be(&[0, 0, (glyf.len() / 2) as u16]);
    let tables: [(&[u8; 4], Vec<u8>); 7] = [
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", be(&[500, 0, 500, 0])),
        (b"loca", loca),
        (b"maxp", maxp),
    ];
    let mut font = be(&[1, 0, 7, 64, 2, 48]);
    let mut at = 12 + 16 * tables.len();
    for (tag, table) in &tables {
        font.extend_from_slice(*tag);
        for four in [0, at, table.len()] {
            font.extend((four as u32).to_be_bytes());
        }
        at += table.len().next_multiple_of(4);
    }
    for (_, table) in tables {
        font.extend(table);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    font
}

#[test]
fn a_font_that_would_draw_too_much_is_not_drawn() {
    let mut runtime = scene("file-font");
    let before = calls(&runtime, "assets.createUrl").len();
    runtime.update(|app, _| app.main_mut().expect("the main screen").refresh_files());
    settle(&mut runtime);
    let number = calls(&runtime, "assets.createUrl")[before].0;
    let url = json!({"relativeUrl": "/api/assets/token/lamp.ttf", "expiresAt": 1});
    answered(&mut runtime, number, url);
    let number = last_fetch(&runtime);
    let font = a_font_of_huge_letters();
    assert!(font.len() < 2000, "{}", font.len());
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let file = Ok(talia_native_client::attached::File {
            bytes: font.into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    });
    settle(&mut runtime);
    assert!((runtime.elements().iter()).any(|one| one.text.as_deref()
        == Some("The font is damaged or unsupported. Save it to open in another app.")));
}

/// The number of the last file asked for.
fn last_fetch(runtime: &Runtime<App>) -> u64 {
    let talia_native::app::Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scene has no server");
    };
    let fetched = actions.iter().rev().find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    fetched.expect("a file is asked for")
}

#[test]
fn a_long_link_of_an_archive_stays_left_of_the_size() {
    let mut runtime = scene("file-archive");
    // A short name is whole in the panel as it is first: the other columns leave it room.
    let short = (runtime.elements().into_iter())
        .find(|one| one.key.as_deref() == Some("entry:readme.md"))
        .expect("the file");
    assert!(short.rect[2] > 55.0, "{:?}", short.rect);
    // A tar of one link, the header by hand.
    let mut tar = vec![0u8; 1536];
    let mut put = |at: usize, bytes: &[u8]| tar[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"outside");
    put(124, b"00000000000");
    put(136, b"00000000000");
    put(148, b"        ");
    put(156, b"2");
    put(157, "../".repeat(30).as_bytes());
    put(257, b"ustar  ");
    let sum: u32 = tar[..512].iter().map(|byte| u32::from(*byte)).sum();
    tar[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let before = calls(&runtime, "assets.createUrl").len();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("data/far.tar".to_owned()));
    });
    settle(&mut runtime);
    let number = calls(&runtime, "assets.createUrl")[before].0;
    let url = json!({"relativeUrl": "/api/assets/token/far.tar", "expiresAt": 1});
    answered(&mut runtime, number, url);
    let number = last_fetch(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let file = Ok(talia_native_client::attached::File {
            bytes: tar.into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    });
    settle(&mut runtime);
    let elements = runtime.elements();
    let name = (elements.iter())
        .find(|one| one.key.as_deref() == Some("entry:outside"))
        .expect("the link");
    let size = (elements.iter())
        .find(|one| one.text.as_deref() == Some("Size"))
        .expect("the column");
    // It takes the room of its column, and no more.
    let end = name.rect[0] + name.rect[2];
    let column = size.rect[0] + size.rect[2] - 60.0;
    assert!(
        end <= size.rect[0] && end >= column - 20.0,
        "{:?} {:?}",
        name.rect,
        size.rect
    );
}

/// Whether something that is drawn says exactly this.
fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.as_deref() == Some(words))
}

#[test]
fn a_database_shows_a_table_page_by_page() {
    let mut runtime = scene("file-database");
    assert!(reads(&runtime, "readings (60 rows)"));
    assert!(reads(&runtime, "1–50 of 60"));
    assert!(reads(&runtime, "checked by hand"));
    assert!(reads(&runtime, "[blob: 2 bytes]"));
    runtime.click("sqlite-after");
    settle(&mut runtime);
    assert!(reads(&runtime, "51–60 of 60"));
    runtime.click("sqlite-before");
    settle(&mut runtime);
    assert!(reads(&runtime, "1–50 of 60"));
}

/// Beside the tree of the files the head has little room: the table's name is cut short.
#[test]
fn a_long_name_of_a_table_stays_clear_of_the_page_buttons() {
    let runtime = scene_in("file-database", (1360.0, 860.0), || scenes::NOW);
    let elements = runtime.elements();
    let [x, _, wide, _] = (elements.iter())
        .find(|one| one.accessible_name.as_deref() == Some("Table"))
        .expect("the list of the tables")
        .rect;
    let [before, ..] = (elements.iter())
        .find(|one| one.key.as_deref() == Some("sqlite-before"))
        .expect("the button")
        .rect;
    let words = (elements.iter())
        .find(|one| one.text.as_deref() == Some("readings (60 rows)"))
        .expect("the name")
        .rect;
    assert!(x + wide <= before, "{x} {wide} {before}");
    assert!(words[0] + words[2] <= before, "{words:?} {before}");
}

#[test]
fn another_table_of_a_database_is_picked_from_the_list() {
    let mut runtime = scene("file-database");
    let [x, y, w, h] = (runtime.elements().into_iter())
        .find(|one| one.accessible_name.as_deref() == Some("Table"))
        .expect("the list of the tables")
        .rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    runtime.click("table:1");
    settle(&mut runtime);
    assert!(reads(&runtime, "stations (2 rows)"));
    assert!(reads(&runtime, "1–2 of 2"));
    assert!(reads(&runtime, "Tides"));
}

#[test]
fn a_file_that_is_no_database_says_so_and_refresh_reads_it_again() {
    let mut runtime = scene("file-database-damaged");
    assert!(reads(&runtime, "This file is not a SQLite database."));
    assert!(runtime.find("file-save").is_some());
    let before = calls(&runtime, "assets.createUrl").len();
    runtime.update(|app, _| app.main_mut().expect("the main screen").refresh_files());
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "assets.createUrl").len(), before + 1);
}

/// How long a file the last one that was asked for may be.
fn largest_of_last_fetch(runtime: &Runtime<App>) -> usize {
    let talia_native::app::Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scene has no server");
    };
    let largest = actions.iter().rev().find_map(|action| match action {
        Action::Fetch {
            source: Source::Sized { largest, .. },
            ..
        } => Some(*largest),
        _ => None,
    });
    largest.expect("a database is asked for")
}

/// Answers the last request for a file with `bytes`.
pub(crate) fn arrive(runtime: &mut Runtime<App>, bytes: &[u8]) {
    let number = last_fetch(runtime);
    let file = Ok(File {
        bytes: bytes.into(),
        decoded: None,
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Fetched { number, file });
    });
    settle(runtime);
}

/// A database of one table with one row: a sentence that is longer than a column is wide.
const LOG: &str = "U1FMaXRlIGZvcm1hdCAzAAIAAQEAQCAgAAAAAgAAAAIAAAAAAAAAAAAAAAEAAAAEAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAC52iQ0AAAABAdAAAdAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAuAQYXExMBRXRhYmxlbG9nbG9nAkNSRUFURSBUQUJMRSBsb2coZW50cnkgVEVYVCkNAAAAAQF6AAF6AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBAwEDgg1UaGUgZm9nIGNhbWUgaW4gZnJvbSB0aGUgd2VzdCBhbmQgdGhlIGxhbXAgd2FzIGxpdCBlYXJseSwgc28gdGhlIGJvYXRzIHRoYXQgd2VyZSBzdGlsbCBvdXQgaGFkIGl0IHRvIHN0ZWVyIGJ5IG9uIHRoZWlyIHdheSBob21lLg==";

const SENTENCE: &str = "The fog came in from the west and the lamp was lit early, so the boats \
                        that were still out had it to steer by on their way home.";

/// The addresses of files that were asked for. The icons of the projects are asked for by the clock
/// and after a lost connection, whatever is open.
fn asked_files(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let mut asked = calls(runtime, "assets.createUrl");
    asked.retain(|(_, asked)| asked["resource"]["_tag"] != "project-favicon");
    asked
}

/// Signs the address that was asked for last.
pub(crate) fn signs(runtime: &mut Runtime<App>) {
    let (number, _) = asked_files(runtime).pop().expect("asked for");
    let url = json!({"relativeUrl": "/api/assets/token/tides.db", "expiresAt": 1});
    answered(runtime, number, url);
}

pub(crate) fn asks_again(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.main_mut().expect("the main screen").refresh_files());
    settle(runtime);
    signs(runtime);
}

#[test]
fn a_long_cell_of_a_database_is_wrapped() {
    let mut runtime = scene("file-database");
    asks_again(&mut runtime);
    let bytes = base64::engine::general_purpose::STANDARD.decode(LOG);
    arrive(&mut runtime, &bytes.expect("the database"));
    let [_, _, wide, high] = (runtime.elements().into_iter())
        .find(|one| one.text.as_deref() == Some(SENTENCE))
        .expect("the cell")
        .rect;
    assert!(wide <= 320.0, "{wide}");
    assert!(high > 40.0, "{high}");
}

#[test]
fn a_database_of_a_message_shows_its_table() {
    let mut runtime = scene("file-database-attachment");
    assert!(reads(&runtime, "tides.db"));
    assert!(reads(&runtime, "readings (60 rows)"));
    assert!(reads(&runtime, "60 rows \u{b7} 5 columns \u{b7} 3.50 KB"));
    runtime.click("sqlite-after");
    settle(&mut runtime);
    assert!(reads(&runtime, "51\u{2013}60 of 60"));
    // It is kept, and not asked for again.
    let asked = calls(&runtime, "assets.createUrl");
    let asked = { asked.iter() }.filter(|one| one.1["resource"]["_tag"] == "attachment");
    assert_eq!(asked.count(), 1);
    assert!(runtime.find("attachment-save").is_some());
}

/// The file `name` of a message is opened, does not reach the server, is opened again by its card,
/// does not reach it again, and is asked for once more when the server is back.
fn lost_and_asked_for_again(name: &'static str, said: &str) -> Runtime<App> {
    let mut runtime = scene("file-database-attachment");
    let asked = |runtime: &Runtime<App>| asked_files(runtime).len();
    let open = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_attachment("sent-later", name);
        });
        settle(runtime);
    };
    let loses = |runtime: &mut Runtime<App>| {
        let (number, _) = asked_files(runtime).pop().expect("asked for");
        runtime.update(move |app, _| {
            let refusal = Refusal {
                tag: NOT_REACHED.to_owned(),
                text: String::new(),
            };
            app.main_mut()
                .expect("the main screen")
                .heard(Event::Answered {
                    number,
                    answer: Err(refusal),
                });
        });
        settle(runtime);
        let mut shown = runtime.elements().into_iter();
        let says = shown.any(|one| one.text.is_some_and(|text| text.starts_with(said)));
        assert!(says, "{name}");
    };
    open(&mut runtime);
    loses(&mut runtime);
    // Its card, pressed again.
    let before = asked(&runtime);
    open(&mut runtime);
    assert_eq!(asked(&runtime), before + 1, "{name}");
    loses(&mut runtime);
    // And the server's return.
    for connection in [
        Connection::Connecting { failures: 1 },
        Connection::Connected { failures: 0 },
    ] {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(&mut runtime);
    }
    assert_eq!(asked(&runtime), before + 2, "{name}");
    runtime
}

#[test]
fn a_file_of_a_message_that_did_not_reach_the_server_is_asked_for_again() {
    let mut runtime = lost_and_asked_for_again("log.db", "Couldn't load this database");
    signs(&mut runtime);
    assert_eq!(largest_of_last_fetch(&runtime), LARGE_BYTES);
    lost_and_asked_for_again("log.tgz", "Couldn't load this archive");
    lost_and_asked_for_again("log.woff2", "Couldn't load this font");
}

#[test]
fn an_archive_of_a_message_lists_its_folders_and_opens_a_file_of_them() {
    let mut runtime = scene("file-archive-attachment");
    assert!(reads(&runtime, "harbour.zip"));
    assert!(runtime.find("attachment-save").is_some());
    runtime.click("entry:notes");
    settle(&mut runtime);
    runtime.click("entry:tides.txt");
    settle(&mut runtime);
    let line = "0001 high water at four, says tide@example.com";
    assert!(says(&runtime, line));
    // It stays as it is while another tab is shown, and is not asked for again.
    let asked = asked_files(&runtime).len();
    for name in ["notes/tides.md", ""] {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            if name.is_empty() {
                main.open_attachment("sent-harbour", "harbour.zip");
            } else {
                main.open_surface(Surface::File(name.to_owned()));
            }
        });
        settle(&mut runtime);
    }
    assert!(says(&runtime, line));
    assert_eq!(asked_files(&runtime).len(), asked);
}

#[test]
fn a_font_of_a_message_shows_a_sample() {
    let runtime = scene("file-font-attachment");
    assert!(says(&runtime, "Font preview"));
    assert!(reads(&runtime, "lamp.ttf"));
    assert!(runtime.find("attachment-save").is_some());
}

#[test]
fn a_database_over_the_limit_is_read_when_a_person_asks_for_it() {
    let mut runtime = scene("file-database-large");
    assert!(reads(&runtime, "This database is too large to preview."));
    assert_eq!(largest_of_last_fetch(&runtime), MAX_BYTES);
    let before = calls(&runtime, "assets.createUrl").len();
    runtime.click("sqlite-anyway");
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "assets.createUrl").len(), before + 1);
    signs(&mut runtime);
    assert_eq!(largest_of_last_fetch(&runtime), LARGE_BYTES);
    // Once asked for, a new read does not ask again.
    asks_again(&mut runtime);
    assert_eq!(largest_of_last_fetch(&runtime), LARGE_BYTES);
}

#[test]
fn a_database_of_this_computer_is_read_however_large_it_is() {
    let mut runtime = scene("file-database");
    assert_eq!(largest_of_last_fetch(&runtime), MAX_BYTES);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").origin = "http://127.0.0.1:3000".to_owned();
    });
    asks_again(&mut runtime);
    assert_eq!(largest_of_last_fetch(&runtime), LARGE_BYTES);
}
