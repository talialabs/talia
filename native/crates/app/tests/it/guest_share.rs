//! Sharing a thread with a guest: who is offered it, the link, which is a secret, the mark over
//! the thread, and the guest's messages.

use rune::{Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::app::{App, Main};
use talia_native::guest_share_scenes::{LINK, OWNER, active, messages, offered, say};
use talia_native::scenes::NOW;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event, Refusal};

use crate::threads::right_click;
use crate::window::{actions, main_of, toasted};
use crate::{scene, settle};

/// The calls of this method, with their numbers.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The commands about a guest, with their numbers and without their own ids.
fn commands(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let mut sent = calls(runtime, "orchestration.dispatchCommand");
    sent.retain(|(_, one)| one.to_string().contains("guest"));
    for (_, one) in &mut sent {
        let one = one.as_object_mut().expect("a command");
        assert!(one.remove("commandId").is_some());
        one.remove("messageId");
    }
    sent
}

fn change(runtime: &mut Runtime<App>, change: impl Fn(&mut Main) + 'static) {
    runtime.update(move |app, _| change(app.main_mut().expect("the main screen")));
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    change(runtime, move |main| {
        let answer = answer.clone();
        main.heard(Event::Answered { number, answer });
    });
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn disabled(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).disabled
}

/// The words on the screen.
fn words(runtime: &Runtime<App>) -> String {
    let all = runtime.elements().into_iter();
    all.filter_map(|one| Some(one.text? + "\n")).collect()
}

/// Everything the elements say of themselves, the field of the link apart.
fn said(runtime: &Runtime<App>) -> String {
    let all = runtime.elements().into_iter();
    all.map(|one| {
        let own = one.key.as_deref() == Some("guest-link-text");
        let text = one.text.filter(|_| !own).unwrap_or_default();
        let name = one.accessible_name.unwrap_or_default();
        format!(
            "{}\n{}\n{name}\n{text}\n",
            one.path,
            one.label.unwrap_or_default()
        )
    })
    .collect()
}

/// The words of the open menu.
fn entries(runtime: &Runtime<App>) -> Vec<String> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.role.starts_with("menuitem"))
        .filter_map(|one| one.accessible_name)
        .collect()
}

const ENTRY: &str = "Share with guest\u{2026}";

/// A thread, its menu open, on a server with guest links and for a session that may `scopes`.
fn menu(scopes: &'static [&'static str], server: fn(&mut Main)) -> Runtime<App> {
    let mut runtime = scene("tools");
    change(&mut runtime, move |main| {
        main.open_title_menu("t1", None, NOW);
        offered(main, scopes);
        server(main);
    });
    runtime
}

#[test]
fn who_may_make_a_link_is_offered_it_in_both_menus() {
    let mut runtime = menu(&OWNER, |_| ());
    let title = entries(&runtime);
    let at = |word: &str| title.iter().position(|one| one == word);
    assert!(at(ENTRY).is_some(), "{title:?}");
    press(&mut runtime, "title-menu-ShareWithGuest");
    assert!(runtime.find("guest-dialog").is_some());
    press(&mut runtime, "guest-cancel");
    assert!(runtime.find("guest-dialog").is_none());
    right_click(&mut runtime, "thread-t1");
    assert!(entries(&runtime).iter().any(|one| one == ENTRY));
    press(&mut runtime, "thread-menu-share-with-guest");
    assert!(runtime.find("guest-dialog").is_some());
    // Nothing was asked of the server yet.
    assert_eq!(calls(&runtime, "guestShare.create"), []);
}

/// What the session may do, and what is changed at the server.
type Case = (&'static [&'static str], fn(&mut Main));

#[test]
fn nobody_else_is_offered_it() {
    let off = |main: &mut Main| {
        let mut config = main.server_config().value().clone();
        config["settings"]["guestSharingEnabled"] = json!(false);
        main.set_config(&config);
    };
    let denied = |main: &mut Main| {
        let mut config = main.server_config().value().clone();
        config["managedPolicy"] = json!({"limits": {"connect": false}});
        main.set_config(&config);
    };
    let cases: [Case; 5] = [
        (&["orchestration:read", "orchestration:operate"], |_| ()),
        (&["access:write"], |_| ()),
        (&[], |_| ()),
        (&OWNER, off),
        (&OWNER, denied),
    ];
    for (at, (scopes, server)) in cases.into_iter().enumerate() {
        crate::still::forget();
        let mut runtime = menu(scopes, server);
        let shown = entries(&runtime);
        assert!(
            !shown.is_empty() && shown.iter().all(|one| one != ENTRY),
            "{at}: {shown:?}"
        );
        // Nor by another way.
        change(&mut runtime, |main| {
            main.close_title_menu();
            main.open_guest_share("t1");
        });
        assert!(runtime.find("guest-dialog").is_none(), "{at}");
    }
    // While nobody knows what the session may, it is not offered either.
    crate::still::forget();
    let mut runtime = scene("tools");
    change(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["settings"]["guestSharingEnabled"] = json!(true);
        main.set_config(&config);
        main.open_title_menu("t1", None, NOW);
    });
    assert!(entries(&runtime).iter().all(|one| one != ENTRY));
}

#[test]
fn the_link_is_made_once_and_copied_and_goes_with_the_dialog() {
    let mut runtime = scene("guest-link");
    press(&mut runtime, "guest-create");
    let made = calls(&runtime, "guestShare.create");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, json!({"threadId": "t1"}));
    // Under way: no second one, and the dialog stays, as the link is told only once.
    assert!(disabled(&runtime, "guest-create") && disabled(&runtime, "guest-cancel"));
    change(&mut runtime, |main| {
        main.create_guest_link();
        main.close_guest_share();
    });
    assert_eq!(calls(&runtime, "guestShare.create").len(), 1);
    assert!(runtime.find("guest-dialog").is_some());

    let link = json!({"url": LINK, "share": active()});
    answer(&mut runtime, made[0].0, Ok(link));
    assert!(runtime.find("guest-link-text").is_some());
    // Drawn, and nowhere else: not in a name, a notice or what is printed.
    let secret = LINK.rsplit('.').next().expect("a signature");
    assert!(!said(&runtime).contains(secret));
    let tree = format!("{:?}", runtime.accessibility_tree());
    assert!(tree.contains("Guest link"), "no tree: {tree}");
    assert!(!tree.contains(secret), "{tree}");
    assert_eq!(toasted(&runtime), None);
    let step = &main_of(&runtime).guest_dialog().expect("the dialog").step;
    assert!(!format!("{step:?}").contains(secret));
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "guest-copy");
    let copied = board.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some(LINK));
    assert!(
        main_of(&runtime)
            .guest_dialog()
            .is_some_and(|one| one.copied())
    );

    press(&mut runtime, "guest-done");
    assert!(main_of(&runtime).guest_dialog().is_none());
    // Opened again it asks anew, and does not know the link.
    change(&mut runtime, |main| main.open_guest_share("t1"));
    assert!(runtime.find("guest-link-text").is_none());
    assert!(!disabled(&runtime, "guest-create"));
}

/// Where the app hides a pairing link it hides this one.
#[test]
fn the_link_is_not_shown_while_secrets_are_hidden() {
    let mut runtime = scene("guest-link-made");
    let is_drawn = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        // What is hidden is drawn as nothing and hears nothing.
        all.any(|one| one.key.as_deref() == Some("guest-link-text") && !one.inert)
    };
    assert!(is_drawn(&runtime));
    change(&mut runtime, |main| {
        main.keep_preference("broadcastMode", json!(true));
    });
    assert!(!is_drawn(&runtime));
}

#[test]
fn why_no_link_was_made_stands_in_the_dialog() {
    let mut runtime = scene("guest-link");
    for (told, shown) in [
        (
            "Guest links need a running Talia Connect tunnel.",
            "Guest links need a running Talia Connect tunnel.",
        ),
        ("", "Could not create a guest link."),
    ] {
        press(&mut runtime, "guest-create");
        let (number, _) = calls(&runtime, "guestShare.create").pop().expect("a call");
        let refusal = Refusal {
            tag: "GuestShareCreateError".into(),
            text: told.into(),
        };
        answer(&mut runtime, number, Err(refusal));
        let texts = words(&runtime);
        assert!(texts.contains(shown), "{texts}");
        assert_eq!(toasted(&runtime), None);
    }
    // An answer without a link is none.
    press(&mut runtime, "guest-create");
    let (number, _) = calls(&runtime, "guestShare.create").pop().expect("a call");
    answer(&mut runtime, number, Ok(json!({})));
    assert!(runtime.find("guest-error").is_some());
    assert!(!disabled(&runtime, "guest-create"));
}

#[test]
fn the_mark_says_how_the_thread_is_shared_and_ends_it() {
    let mut runtime = scene("guest-link-active");
    assert!(words(&runtime).contains("Guest link active"));
    press(&mut runtime, "stop-sharing");
    let sent = commands(&runtime);
    let close = json!({"type": "thread.guest-share.close", "threadId": "t1"});
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, close);
    // Once is enough.
    assert!(disabled(&runtime, "stop-sharing"));
    let refusal = Refusal {
        tag: String::new(),
        text: "The disk is full.".into(),
    };
    answer(&mut runtime, sent[0].0, Err(refusal));
    let (title, text) = toasted(&runtime).expect("a notice");
    assert_eq!(
        (title.as_str(), text.as_str()),
        ("Could not stop sharing", "The disk is full.")
    );
    press(&mut runtime, "stop-sharing");
    let (number, _) = commands(&runtime).pop().expect("a command");
    answer(&mut runtime, number, Ok(json!({"sequence": 41})));
    assert!(disabled(&runtime, "stop-sharing"));
    change(&mut runtime, |main| say(main, &Value::Null));
    assert!(runtime.find("guest-share").is_none());

    crate::still::forget();
    let runtime = scene("guest-link-expired");
    assert!(words(&runtime).contains("Guest link expired"));
    // It stays until somebody ends it.
    assert!(!disabled(&runtime, "stop-sharing"));
}

#[test]
fn a_guests_message_is_sent_or_dismissed_once() {
    let mut runtime = scene("guest-messages");
    let names = said(&runtime);
    assert!(names.contains("2 guest messages waiting"), "{names}");
    assert!(words(&runtime).contains("Ada is a guest"));
    // The one that was sent is a message of the thread.
    assert!(runtime.find("guest-message:guest-0").is_none());
    let of = |message: &str, key: &str| format!("guest-message:{message}/answers/{key}");
    press(&mut runtime, &of("guest-1", "guest-send"));
    press(&mut runtime, &of("guest-2", "guest-dismiss"));
    let sent = commands(&runtime);
    let payloads: Vec<&Value> = sent.iter().map(|(_, one)| one).collect();
    let send = json!({"type": "message.dispatch", "threadId": "t1", "guestMessageId": "guest-1",
        "text": "", "attachments": [], "dispatchMode": {"type": "queue_after_active"},
        "createdBy": "user", "creationSource": "web"});
    let dismiss = json!({"type": "thread.guest-message.dismiss", "threadId": "t1",
        "guestMessageId": "guest-2"});
    assert_eq!(payloads, [&send, &dismiss]);
    // A second press, before the server's news, does nothing.
    change(&mut runtime, |main| {
        main.resolve_guest_message("guest-1", true);
        main.resolve_guest_message("guest-1", false);
        // Nor is there one of this name.
        main.resolve_guest_message("guest-0", true);
    });
    assert_eq!(commands(&runtime).len(), 2);
    let refusal = Refusal {
        tag: String::new(),
        text: "The share has ended.".into(),
    };
    answer(&mut runtime, sent[0].0, Err(refusal));
    let (title, _) = toasted(&runtime).expect("a notice");
    assert_eq!(title, "Could not send the guest message");
    press(&mut runtime, &of("guest-1", "guest-send"));
    assert_eq!(commands(&runtime).len(), 3);
}

#[test]
fn a_session_that_only_reads_sees_the_messages_without_buttons() {
    let mut runtime = scene("tools");
    change(&mut runtime, |main| {
        say(main, &messages());
        offered(main, &["orchestration:read"]);
    });
    assert!(runtime.find("guest-share").is_some());
    assert!(runtime.find("guest-message:guest-1").is_some());
    for button in ["stop-sharing", "guest-send", "guest-dismiss"] {
        assert!(runtime.find(button).is_none(), "{button}");
    }
    // Nor by another way.
    change(&mut runtime, |main| {
        main.stop_sharing();
        main.resolve_guest_message("guest-1", true);
    });
    assert_eq!(commands(&runtime), []);
}

#[test]
fn without_a_connection_nothing_can_be_pressed() {
    let mut runtime = scene("guest-messages");
    change(&mut runtime, |main| {
        let mut view = main.view.clone();
        view.connection = Connection::Connecting { failures: 1 };
        main.show_at_once(view);
    });
    assert!(runtime.find("guest-share").is_some());
    change(&mut runtime, |main| {
        main.stop_sharing();
        main.resolve_guest_message("guest-1", true);
    });
    assert_eq!(commands(&runtime), []);
}

#[test]
fn labs_says_what_guest_links_need() {
    let runtime = scene("guest-labs");
    let page = words(&runtime);
    assert!(page.contains("Needs Talia Connect"), "{page}");
    assert!(!page.contains("T3 Connect"), "{page}");
    assert!(!disabled(&runtime, "guest-links-sign-in"));
    crate::still::forget();
    // Without Talia Connect in the app there is nobody to sign in.
    assert!(
        scene("turn-fold-labs")
            .find("guest-links-sign-in")
            .is_none()
    );
}
