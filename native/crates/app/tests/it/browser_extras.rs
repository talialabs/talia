//! What a browser tab asks of the person: what its cards send, and a picker, a download and a
//! sign-in with the real server's browser.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::browser_extras::Saving;
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with};
use talia_native_client::Refusal;
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser_files::Job;
use talia_native_client::browser_settings::profiles;
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

fn say(runtime: &mut Runtime<App>, message: Value) {
    let watched = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Watch { number, .. } => Some(*number),
            _ => None,
        });
    let number = watched.expect("a watched tab");
    runtime.update(|app, _| {
        let seen = Seen::Said(message);
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Seen { number, seen });
    });
    settle(runtime);
}

/// The last file that was asked for, with its number.
fn job(runtime: &Runtime<App>) -> Option<(u64, Job)> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::BrowserFile { number, job } => Some((*number, job.clone())),
            _ => None,
        })
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    });
    settle(runtime);
}

#[test]
fn a_picker_is_cancelled_and_one_that_closes_goes() {
    let mut runtime = scene("browser-files");
    assert!(runtime.find("browser-files:choose").is_some());
    runtime.click("browser-files:cancel");
    let (number, asked) = job(&runtime).expect("an upload");
    let Job::Upload { path, files } = asked else {
        panic!("{asked:?}");
    };
    assert!(path.ends_with("tabId=tab-1&chooser=pick"), "{path}");
    assert!(files.is_empty());
    // Once is enough while it is on its way.
    runtime.click("browser-files:cancel");
    assert_eq!(job(&runtime).expect("the same").0, number);
    answer(&mut runtime, number, Value::Null);
    assert!(runtime.find("browser-files").is_none());

    say(
        &mut runtime,
        json!({"type": "fileChooser", "id": "more", "multiple": true, "accept": ""}),
    );
    assert!(runtime.find("browser-files").is_some());
    say(
        &mut runtime,
        json!({"type": "fileChooserClosed", "id": "more"}),
    );
    assert!(runtime.find("browser-files").is_none());

    // Somebody else's page asks: it is not ours to answer.
    say(
        &mut runtime,
        json!({"type": "fileChooser", "id": "theirs", "multiple": false, "accept": ""}),
    );
    say(
        &mut runtime,
        json!({"type": "control", "controller": "agent", "canOperate": true}),
    );
    assert!(runtime.find("browser-files").is_none());
}

#[test]
fn a_download_is_saved_where_downloads_go() {
    let mut runtime = scene("browser-files");
    runtime.click("browser-download:save:d1");
    let (number, asked) = job(&runtime).expect("a download");
    let Job::Download { path, folder, name } = asked else {
        panic!("{asked:?}");
    };
    assert!(path.ends_with("tabId=tab-1&id=d1"), "{path}");
    assert_eq!(folder, PathBuf::from("/home/keeper/Downloads"));
    assert_eq!(name, "lamp-hours.csv");
    assert!(runtime.find("browser-download:save:d1").is_none());

    answer(
        &mut runtime,
        number,
        json!({"path": "/home/keeper/Downloads/lamp-hours (1).csv"}),
    );
    let main = runtime.state.main().expect("the main screen");
    let saved = Saving::Saved("/home/keeper/Downloads/lamp-hours (1).csv".into());
    assert_eq!(main.browser_extras.offered[0].state, saved);
    assert!(main.browser_extras.offered[0].seen, "its card was drawn");
    runtime.click("browser-download:dismiss:d1");
    assert!(runtime.find("browser-download:d1").is_none());
}

#[test]
fn a_sign_in_takes_a_name_and_a_password() {
    let mut runtime = scene("browser-sign-in");
    assert!(
        runtime.find("browser-dialog").is_none(),
        "one dialog, not two"
    );
    runtime.click("browser-username:who");
    for letter in "ann".chars() {
        runtime.key(rune::Key::Text(letter.to_string()).into());
    }
    runtime.click("browser-password:who");
    enter(&mut runtime, "tide");
    settle(&mut runtime);
    let told = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Tell { message, .. } => serde_json::from_str::<Value>(message).ok(),
            _ => None,
        });
    assert_eq!(
        told,
        Some(
            json!({"type": "dialog", "accept": true, "authChallengeId": "who",
            "username": "ann", "password": "tide"})
        )
    );
    let main = runtime.state.main().expect("the main screen");
    let asked = main
        .browser_sign_in()
        .expect("until the server takes it away");
    assert!(asked.password.text.is_empty());

    say(
        &mut runtime,
        json!({"type": "control", "controller": "you", "canOperate": true, "dialog": null}),
    );
    assert!(runtime.find("browser-sign-in").is_none());
}

#[test]
fn the_agents_pointer_is_shown_over_the_page() {
    let mut runtime = scene("browser-files");
    assert!(runtime.find("browser-agent-pointer").is_some());
    // Once the page is ours and we take it, the agent's pointer goes.
    say(
        &mut runtime,
        json!({"type": "control", "controller": "you", "canOperate": true}),
    );
    assert!(runtime.find("browser-agent-pointer").is_none());
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|element| element.accessible_name.as_deref() == Some(name))
}

/// How wide what has this key is, where it is there.
fn wide(runtime: &Runtime<App>, key: &str) -> Option<f32> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .map(|one| one.rect[2])
}

#[test]
fn a_tab_of_a_profile_with_a_long_name_says_it_and_leaves_room_for_the_address() {
    let plain = scene("browser");
    assert_eq!(wide(&plain, "browser-profile"), None);
    let mut runtime = scene("browser-profile");
    assert_eq!(wide(&runtime, "browser-profile"), Some(112.0));
    let room = |runtime: &Runtime<App>| wide(runtime, "browser-address-room").expect("the address");
    let (with, without) = (room(&runtime), room(&plain));
    assert!(with >= without - 120.0, "{with} and {without}");
    // It is the one of new tabs now, which needs no name.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference(profiles::DEFAULT, json!("p-1"));
    });
    settle(&mut runtime);
    assert_eq!(wide(&runtime, "browser-profile"), None);
}

/// The pages of a small site: a button that opens a file picker, one that downloads, and one that
/// wants a password.
fn answer_request(request: &str) -> String {
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let button = |title: &str, script: &str| {
        format!(
            "<!doctype html><title>{title}</title><body style=\"margin:0\">\
             <button style=\"width:100vw;height:100vh;background:#e8702a\">Press</button>\
             <script>{script}</script>"
        )
    };
    let ok = |kind: &str, extra: &str, body: String| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{extra}Content-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        )
    };
    match path {
        "/pick" => ok(
            "text/html",
            "",
            button(
                "Pick",
                "const file = document.createElement('input'); file.type = 'file';\
                 document.body.append(file); file.style.display = 'none';\
                 document.querySelector('button').onclick = () => file.click();\
                 file.onchange = async () => {\
                   document.title = file.files[0].name + ':' + await file.files[0].text(); };",
            ),
        ),
        "/get" => ok(
            "text/html",
            "",
            button(
                "Get",
                "document.querySelector('button').onclick = () => {\
                   const link = document.createElement('a'); link.href = '/report';\
                   link.download = 'report.csv'; link.click(); };",
            ),
        ),
        "/report" => ok(
            "text/csv",
            "Content-Disposition: attachment; filename=\"report.csv\"\r\n",
            "lamp,hours\n1,9\n".to_owned(),
        ),
        "/secret" => {
            // ann:tide
            if request.contains("Basic YW5uOnRpZGU=") {
                ok(
                    "text/html",
                    "",
                    "<!doctype html><title>Inside</title>".into(),
                )
            } else {
                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"Lamp room\"\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned()
            }
        }
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
    }
}

fn site() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let read = socket.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let _ = socket.write_all(answer_request(&request).as_bytes());
            });
        }
    });
    port
}

fn go(runtime: &mut Runtime<App>, address: &str, title: &str) {
    runtime.click("browser-address");
    enter(runtime, address);
    until(runtime, "the page", |runtime| {
        let main = runtime.state.main();
        let seen = main
            .is_some_and(|main| (main.page.live.as_ref()).is_some_and(|live| live.size.is_some()));
        seen && named(runtime, title)
    });
}

#[test]
fn a_file_is_given_one_is_saved_and_a_password_lets_in() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let port = site();
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("downloads");
    let given = home.path().join("note.txt");
    std::fs::write(&given, "hello").expect("a file");
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "a server with a browser", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.browser_supported())
    });
    runtime.update(|app, _| {
        app.downloads = Some(folder.clone());
    });
    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    runtime.click("open:b");
    until(&mut runtime, "a new tab", |runtime| {
        runtime.find("browser-address").is_some()
    });

    go(&mut runtime, &format!("localhost:{port}/pick"), "Pick");
    runtime.click("browser-page");
    until(&mut runtime, "the picker", |runtime| {
        runtime.find("browser-files:choose").is_some()
    });
    // As the file dialog answers.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.browser_answer_chooser(vec![given.clone()]);
    });
    until(&mut runtime, "the file in the page", |runtime| {
        named(runtime, "note.txt:hello")
    });

    go(&mut runtime, &format!("localhost:{port}/get"), "Get");
    runtime.click("browser-page");
    until(&mut runtime, "the download", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.browser_extras.offered.is_empty())
    });
    let id = runtime
        .state
        .main()
        .expect("the main screen")
        .browser_extras
        .offered[0]
        .download
        .id
        .clone();
    runtime.click(&format!("browser-download:save:{id}"));
    let saved = folder.join("report.csv");
    until(&mut runtime, "the saved file", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            main.browser_extras.offered[0].state == Saving::Saved(saved.clone())
        })
    });
    assert_eq!(
        std::fs::read_to_string(&saved).expect("the download"),
        "lamp,hours\n1,9\n"
    );

    runtime.click("browser-address");
    enter(&mut runtime, &format!("localhost:{port}/secret"));
    until(&mut runtime, "the question", |runtime| {
        let main = runtime.state.main();
        main.and_then(|main| main.browser_sign_in()).is_some()
    });
    // The fields are each question's own.
    let main = runtime.state.main().expect("the main screen");
    let challenge = main
        .browser_sign_in()
        .expect("a question")
        .challenge
        .clone();
    runtime.click(&format!("browser-username:{challenge}"));
    for letter in "ann".chars() {
        runtime.key(rune::Key::Text(letter.to_string()).into());
    }
    runtime.click(&format!("browser-password:{challenge}"));
    enter(&mut runtime, "tide");
    until(&mut runtime, "the page behind it", |runtime| {
        named(runtime, "Inside")
    });

    // The server takes a zoom and a size of the page, and says so.
    let more = format!(
        "browser-more:{}-trigger",
        runtime.state.main().expect("the screen").pane_key()
    );
    runtime.click(&more);
    runtime.click("browser-zoom:in");
    until(&mut runtime, "the zoom", |runtime| {
        named(runtime, "Preview menu") && runtime.find("browser-zoom:in").is_some() && {
            let tab = runtime.state.main().and_then(|main| {
                let live = main.page.live.as_ref()?;
                main.browser_tab(&live.tab)
            });
            tab.is_some_and(|tab| (tab.shown.zoom() - 1.1).abs() < 1e-9)
        }
    });
    runtime.click("browser-device-toggle");
    until(&mut runtime, "the device toolbar", |runtime| {
        runtime.find("browser-rotate").is_some()
    });
    runtime.click("browser-devices:close");
    until(&mut runtime, "a page that fills the panel", |runtime| {
        runtime.find("browser-rotate").is_none()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

fn called(runtime: &Runtime<App>, method: &str) -> Option<Value> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
}

#[test]
fn the_more_menu_changes_how_the_tab_is_shown() {
    let mut runtime = scene("browser-more");
    runtime.click("browser-zoom:in");
    let asked = called(&runtime, "preview.adjust").expect("a zoom");
    assert_eq!(asked["zoomFactor"], 1.1, "{asked}");
    assert_eq!(asked["tabId"], "tab-1");
    // The row of the zoom leaves the menu open; an item closes it.
    assert!(runtime.find("browser-zoom:out").is_some());
    runtime.click("browser-hard-reload");
    let asked = called(&runtime, "preview.adjust").expect("a reload");
    assert_eq!(asked["hardReload"], true, "{asked}");
    assert!(runtime.find("browser-hard-reload").is_none());
    assert!(named(&runtime, "Preview menu"));
}

#[test]
fn the_device_toolbar_gives_the_page_a_size() {
    let mut runtime = scene("browser-devices");
    assert!(runtime.find("browser-devices").is_some());
    runtime.click("browser-rotate");
    let asked = called(&runtime, "preview.resize").expect("a size");
    assert_eq!(
        asked["viewport"],
        json!({"_tag": "freeform", "width": 760, "height": 600})
    );
}

#[test]
fn closing_the_device_toolbar_fills_the_panel_again() {
    let mut runtime = scene("browser-devices");
    runtime.click("browser-devices:close");
    let asked = called(&runtime, "preview.resize").expect("a size");
    assert_eq!(asked["viewport"], json!({"_tag": "fill"}));
}

#[test]
fn a_file_that_was_downloaded_instead_of_shown_can_be_saved() {
    let mut runtime = scene("browser-file");
    assert!(named(&runtime, "Open in browser"));
    runtime.click("browser-file:download");
    let (_, asked) = job(&runtime).expect("a download");
    let Job::Download { path, name, .. } = asked else {
        panic!("{asked:?}");
    };
    assert!(path.ends_with("tabId=tab-1&id=d2"), "{path}");
    assert_eq!(name, "report.pdf");
}

#[test]
fn the_previews_keys_work_while_the_page_has_the_keyboard() {
    let mut runtime = scene("browser");
    runtime.click("browser-page");
    let press = |runtime: &mut Runtime<App>, letter: char| {
        let mac = cfg!(target_os = "macos");
        let mods = Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        };
        runtime.key(KeyEvent {
            key: Key::Command(letter),
            mods,
        });
        settle(runtime);
    };
    let reloads = |runtime: &Runtime<App>| {
        (actions(runtime).iter())
            .filter(|action| {
                matches!(action, Action::Tell { message, .. } if message.contains("\"reload\""))
            })
            .count()
    };
    let before = reloads(&runtime);
    press(&mut runtime, 'r');
    assert_eq!(reloads(&runtime), before + 1);
    press(&mut runtime, '=');
    let asked = called(&runtime, "preview.adjust").expect("a zoom");
    assert_eq!(asked["zoomFactor"], 1.1, "{asked}");
    press(&mut runtime, '-');
    let asked = called(&runtime, "preview.adjust").expect("a zoom");
    assert_eq!(asked["zoomFactor"], 0.9, "{asked}");
    press(&mut runtime, '0');
    let asked = called(&runtime, "preview.adjust").expect("a zoom");
    assert_eq!(asked["zoomFactor"], 1.0, "{asked}");
    press(&mut runtime, 'f');
    assert!(shows(&runtime, "Find on page isn't available"));
    press(&mut runtime, 'l');
    let focused = { runtime.elements().into_iter() }
        .find(|element| element.focused)
        .map(|element| element.path);
    assert!(
        focused
            .as_deref()
            .is_some_and(|path| path.contains("browser-address")),
        "{focused:?}"
    );
}

fn refuse(runtime: &mut Runtime<App>, number: u64, tag: &str, text: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let refusal = Refusal {
            tag: tag.into(),
            text: text.into(),
        };
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    });
    settle(runtime);
}

fn last_call(runtime: &Runtime<App>) -> u64 {
    (actions(runtime).iter().rev())
        .find_map(|action| match action {
            Action::Call { number, .. } => Some(*number),
            _ => None,
        })
        .expect("a call")
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().iter().any(|one| {
        [&one.text, &one.label, &one.accessible_name]
            .into_iter()
            .any(|said| said.as_deref().is_some_and(|said| said.contains(words)))
    })
}

#[test]
fn the_dialogs_files_go_only_to_the_picker_it_was_opened_for() {
    let mut runtime = scene("browser-files");
    assert!(
        shows(&runtime, "A page at http://localhost:5173 asks for"),
        "who asks"
    );
    runtime.click("browser-files:choose");
    say(
        &mut runtime,
        json!({"type": "fileChooser", "id": "other", "multiple": false, "accept": ""}),
    );
    runtime
        .resolve_file_dialog_files(Some(vec!["/home/keeper/secret.txt".into()]))
        .expect("a dialog");
    settle(&mut runtime);
    assert!(job(&runtime).is_none(), "{:?}", job(&runtime));
    assert!(shows(&runtime, "The files were not sent"));

    runtime.click("browser-files:choose");
    runtime
        .resolve_file_dialog_files(Some(vec!["/home/keeper/note.txt".into()]))
        .expect("a dialog");
    settle(&mut runtime);
    let (_, asked) = job(&runtime).expect("an upload");
    assert!(matches!(asked, Job::Upload { path, .. } if path.ends_with("chooser=other")));
}

#[test]
fn files_dropped_on_the_picker_answer_it_and_one_file_means_one() {
    let mut runtime = scene("browser-files");
    let drop = |runtime: &mut Runtime<App>, files: &[&str]| {
        let found = runtime.elements();
        let found = found
            .iter()
            .find(|one| one.path.ends_with("/browser-files"));
        let [x, y, w, _] = found.expect("the picker").rect;
        let over = Some((x + w / 2.0, y + 12.0));
        let files: Vec<std::path::PathBuf> = files.iter().map(Into::into).collect();
        runtime.drag_files(files.clone(), over);
        settle(runtime);
        runtime.drop_files(files, over);
        settle(runtime);
    };
    say(
        &mut runtime,
        json!({"type": "fileChooser", "id": "one", "multiple": false, "accept": ".csv,.txt"}),
    );
    assert!(shows(&runtime, "Accepts .csv,.txt"));
    drop(&mut runtime, &["/home/keeper/a.csv", "/home/keeper/b.csv"]);
    assert!(job(&runtime).is_none(), "{:?}", job(&runtime));
    assert!(shows(&runtime, "The page takes one file."));
    drop(&mut runtime, &["/home/keeper/a.csv"]);
    let (_, asked) = job(&runtime).expect("an upload");
    let Job::Upload { path, files } = asked else {
        panic!("{asked:?}");
    };
    assert!(path.ends_with("chooser=one"), "{path}");
    assert_eq!(files, [std::path::PathBuf::from("/home/keeper/a.csv")]);
}

#[test]
fn who_lost_control_while_choosing_sends_nothing() {
    let mut runtime = scene("browser-files");
    runtime.click("browser-files:choose");
    say(
        &mut runtime,
        json!({"type": "control", "controller": "agent", "canOperate": true}),
    );
    runtime
        .resolve_file_dialog_files(Some(vec!["/home/keeper/secret.txt".into()]))
        .expect("a dialog");
    settle(&mut runtime);
    assert!(job(&runtime).is_none(), "{:?}", job(&runtime));
    assert!(shows(&runtime, "The files were not sent"));
}

#[test]
fn a_refused_upload_and_a_lost_one_are_told_apart() {
    let upload = |runtime: &mut Runtime<App>| {
        runtime.click("browser-files:choose");
        runtime
            .resolve_file_dialog_files(Some(vec!["/home/keeper/note.txt".into()]))
            .expect("a dialog");
        settle(runtime);
        job(runtime).expect("an upload").0
    };
    let mut runtime = scene("browser-files");
    let number = upload(&mut runtime);
    refuse(&mut runtime, number, "", "It is too large.");
    assert!(shows(&runtime, "Could not send the files"));

    let number = upload(&mut runtime);
    refuse(
        &mut runtime,
        number,
        "NotReached",
        "The server did not answer.",
    );
    assert!(shows(&runtime, "not known whether the page got the files"));

    runtime.click("browser-files:cancel");
    let number = job(&runtime).expect("a cancel").0;
    refuse(&mut runtime, number, "", "The server answered with 500.");
    assert!(shows(&runtime, "Could not cancel the page's file request"));
}

#[test]
fn a_fourth_download_takes_no_place_of_one_that_is_not_done() {
    let mut runtime = scene("browser-files");
    runtime.click("browser-download:save:d1");
    let number = job(&runtime).expect("a download").0;
    assert!(
        runtime.find("browser-download:dismiss:d1").is_none(),
        "saving"
    );
    for id in ["d5", "d6", "d7"] {
        say(
            &mut runtime,
            json!({"type": "download", "id": id, "fileName": id, "sizeBytes": 1}),
        );
    }
    refuse(&mut runtime, number, "", "The disk is full.");
    assert!(shows(&runtime, "The disk is full."));
    assert!(shows(&runtime, "1 more downloads"));
}

#[test]
fn a_second_question_empties_the_fields_and_an_old_press_answers_nothing() {
    let mut runtime = scene("browser-sign-in");
    runtime.click("browser-password:who");
    runtime.key(rune::Key::Text("zxqv".to_string()).into());
    settle(&mut runtime);
    assert!(!shows(&runtime, "zxqv"), "masked");
    say(
        &mut runtime,
        json!({"type": "control", "controller": "you", "canOperate": true, "dialog": {
            "type": "auth", "message": "Again", "authChallengeId": "again",
        }}),
    );
    let main = runtime.state.main().expect("the main screen");
    let asked = main.browser_sign_in().expect("a question");
    assert!(asked.password.text.is_empty() && asked.username.text.is_empty());
    let told = actions(&runtime).len();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.answer_browser_sign_in("who", true);
    });
    assert_eq!(actions(&runtime).len(), told);
}

#[test]
fn what_the_menu_clears_says_how_it_failed() {
    for (key, tag, words) in [
        (
            "browser-clear-cookies",
            "",
            "Unable to change the browser tab",
        ),
        (
            "browser-clear-cache",
            "NotReached",
            "not known whether the browser tab was changed",
        ),
    ] {
        let mut runtime = scene("browser-more");
        runtime.click(key);
        let number = last_call(&runtime);
        refuse(&mut runtime, number, tag, "No.");
        assert!(shows(&runtime, words), "{words}");
    }
}
