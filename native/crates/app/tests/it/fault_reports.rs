//! Settings, Reports: a report leaves by one press under its exact text, and by nothing else.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::fault_reports_scenes::reports;
use talia_native::{SIZE, host_with};
use talia_native_client::fault_reports::{LIST, SEND};
use talia_native_client::{Action, Call, Event, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::report_box::not_the_app;
use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// The page is long: who presses scrolls there first. Two presses at one place would be a double one,
/// so some time goes by between them.
fn click(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..90 {
        runtime.frame(FRAME);
    }
    runtime.update(|_, tx| tx.scroll_into_view(key.to_owned()));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

fn there(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// Every word on the screen.
fn said(runtime: &Runtime<App>) -> String {
    let words = runtime.elements().into_iter().filter_map(|one| one.text);
    words.collect::<Vec<_>>().join("\n")
}

fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Call)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
        .collect()
}

/// The server answers the newest call of `method`.
fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let number = asked(runtime, method).last().expect("a call").0;
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

#[test]
fn a_report_is_sent_with_the_text_in_view_by_one_press() {
    let mut runtime = scene("settings-reports");
    assert!(!there(&runtime, "report-send"), "nothing to press yet");
    click(&mut runtime, "report-look-picture");
    let words = said(&runtime);
    let picture = reports()["reports"][0].clone();
    for part in ["title", "body"] {
        let exact = picture[part].as_str().expect("a text");
        assert!(
            words.contains(exact),
            "{part} is not whole in view: {words}"
        );
    }
    assert!(asked(&runtime, SEND).is_empty(), "looking sends nothing");

    click(&mut runtime, "report-send");
    click(&mut runtime, "report-send");
    let sent = asked(&runtime, SEND);
    let [(_, call)] = &sent[..] else {
        panic!("one call, not {}", sent.len());
    };
    assert_eq!(
        call.payload,
        json!({"id": "picture", "title": picture["title"], "body": picture["body"]})
    );
    assert!(!call.asks_again(), "never sent twice by itself");

    let lists = asked(&runtime, LIST).len();
    let issue = "https://github.example/talialabs/talia/issues/8";
    answer(
        &mut runtime,
        SEND,
        Ok(json!({"sent": true, "issue": issue})),
    );
    assert_eq!(
        asked(&runtime, LIST).len(),
        lists + 1,
        "the list is read anew"
    );
    // An answer from before the press comes late: it does not know that the report was sent.
    let old = asked(&runtime, LIST)[0].0;
    let mut list = reports();
    list["reports"][0]["sentAt"] = "2026-12-21T12:00:00.000Z".into();
    list["reports"][0]["issue"] = issue.into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: old,
        answer: Ok(json!({"repository": "x", "perDay": 5, "left": 5, "more": 0, "reports": []})),
    });
    settle(&mut runtime);
    assert!(there(&runtime, "report-picture"));
    answer(&mut runtime, LIST, Ok(list));
    assert!(!there(&runtime, "report-send"));
    assert!(there(&runtime, "report-issue"));
}

/// The first press on "Look at it" of the second report closes the text of the first, and all below
/// it glides up: the button that sends the second comes to where the pointer still is.
#[test]
fn a_double_press_on_look_at_it_sends_nothing() {
    let mut reached = 0;
    for pause in [0.1, 0.2, 0.3, 0.4, 0.5, 0.6] {
        let mut runtime = scene("settings-reports");
        let mut list = reports();
        let mut second = list["reports"][0].clone();
        second["id"] = "second".into();
        list["reports"] = json!([list["reports"][0], second]);
        let main = runtime.state.main_mut().expect("the main screen");
        main.show_reports(&list);
        settle(&mut runtime);
        click(&mut runtime, "report-look-picture");
        runtime.update(|_, tx| tx.scroll_into_view("report-look-second"));
        settle(&mut runtime);

        let [x, y, width, height] = place(&runtime, "report-look-second");
        let at = [x + width / 2.0, y + height / 2.0];
        press(&mut runtime, at);
        let mut left = pause;
        while left > 0.0 {
            runtime.frame(FRAME);
            left -= FRAME;
        }
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.open_report(), Some("second"));
        let [x, y, width, height] = place(&runtime, "report-send");
        let under = (x..=x + width).contains(&at[0]) && (y..=y + height).contains(&at[1]);
        reached += usize::from(under);
        press(&mut runtime, at);
        settle(&mut runtime);
        assert!(asked(&runtime, SEND).is_empty(), "after {pause} s");
    }
    assert!(reached > 0, "the button never came under the pointer");
}

/// Down and up as a hand does it.
fn press(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

fn place(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.key.as_deref() == Some(key) && !one.exiting);
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

#[test]
fn what_is_held_back_or_sent_has_no_button() {
    let mut runtime = scene("settings-reports");
    for id in ["name", "there", "unclear"] {
        click(&mut runtime, &format!("report-look-{id}"));
        assert!(there(&runtime, "report-whole"), "{id}");
        assert!(!there(&runtime, "report-send"), "{id}");
        let main = runtime.state.main_mut().expect("the main screen");
        main.send_report(id);
        // Nor one that is not in view.
        main.send_report("picture");
    }
    click(&mut runtime, "report-look-name");
    assert!(said(&runtime).contains("It cannot be sent. Something in it is private"));
    assert!(asked(&runtime, SEND).is_empty());
}

#[test]
fn a_refusal_is_said_and_the_day_has_an_end() {
    let mut runtime = scene("settings-reports-open");
    click(&mut runtime, "report-send");
    let why = "The report is another one now than the one you saw, so nothing was sent.";
    answer(&mut runtime, SEND, Ok(json!({"sent": false, "why": why})));
    assert!(said(&runtime).contains(why));
    assert!(!there(&runtime, "report-page"));
    let mut list = reports();
    answer(&mut runtime, LIST, Ok(list.clone()));

    click(&mut runtime, "report-send");
    let page = "https://github.com/talialabs/talia/issues/new?title=x";
    let refused = json!({"sent": false, "why": "Sign in and retry.", "page": page});
    answer(&mut runtime, SEND, Ok(refused));
    assert!(there(&runtime, "report-page"));

    list["left"] = 0.into();
    answer(&mut runtime, LIST, Ok(list));
    assert!(said(&runtime).contains("5 reports were sent in the last day."));
    let before = asked(&runtime, SEND).len();
    click(&mut runtime, "report-send");
    assert_eq!(asked(&runtime, SEND).len(), before, "the button is off");
}

#[test]
fn a_server_without_reports_says_so() {
    let mut runtime = scene("settings-reports");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    main.open_settings(Page::Reports);
    settle(&mut runtime);
    let refusal = Refusal {
        tag: String::new(),
        text: "The server answered 404 Not Found.".to_owned(),
    };
    answer(&mut runtime, LIST, Err(refusal));
    assert!(said(&runtime).contains("404"));
    click(&mut runtime, "reports-again");
    answer(&mut runtime, LIST, Ok(reports()));
    assert!(there(&runtime, "report-picture"));
}

#[test]
fn a_sign_in_that_may_not_report_is_told_what_to_do() {
    let mut runtime = scene("settings-reports-open");
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .environment = "Desk".to_owned();
    click(&mut runtime, "report-send");
    answer(&mut runtime, SEND, Err(not_the_app()));
    assert!(there(&runtime, "report-failure"));
    assert!(said(&runtime).contains("Run “talia pair” there."));
    answer(&mut runtime, LIST, Err(not_the_app()));
    let words = said(&runtime);
    assert!(
        words.contains("The sign-in that this app has on Desk"),
        "{words}"
    );
    assert!(there(&runtime, "reports-again"));
}

// ---- the real server ----

/// The app's own session is let in. Nothing is pressed here: a real server would send it.
#[test]
fn the_real_server_shows_the_app_its_reports() {
    let home = Home::new();
    let folder = home.path().join("base/userdata/reports");
    std::fs::create_dir_all(&folder).expect("a folder");
    let report = json!({"format": 1, "id": "one", "createdAt": "2026-12-21T11:00:00.000Z",
        "lastSeenAt": "2026-12-21T11:00:00.000Z", "seen": 1, "state": "open", "kind": "bug",
        "place": "server", "subject": null, "expected": "It starts.",
        "actual": "The program ended at once.", "steps": "", "version": "unknown",
        "system": "linux x86_64"});
    std::fs::write(folder.join("one.json"), report.to_string()).expect("a report");
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (_server, link) = tokio.block_on(async {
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
        main.is_some_and(|main| main.thread().is_some() && main.server_config().loaded())
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Reports);
    until(&mut runtime, "the report", |runtime| {
        main_of(runtime).fault_reports().is_some() && there(runtime, "report-look-one")
    });
    click(&mut runtime, "report-look-one");
    assert!(said(&runtime).contains("server: The program ended at once"));
    assert!(there(&runtime, "report-send"));
}
