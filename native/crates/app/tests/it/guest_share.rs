//! Sharing a thread with a guest: who is offered it, the link, which is a secret, the mark over
//! the thread, and the guest's messages.

use base64::Engine as _;
use rune::{Key, KeyEvent, Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::SIZE;
use talia_native::app::{App, Main};
use talia_native::guest_share_scenes::{
    LINK, OWNER, active, long_name, messages, offered, say, tall,
};
use talia_native::scenes::NOW;
use talia_native_client::alerts::Facts;
use talia_native_client::attached::{File, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::usage::SESSION;
use talia_native_client::{Action, Event, Refusal};

use crate::access::polled;
use crate::double_press::{self, has, middle, wait};
use crate::no_second_approve::tab_to;
use crate::threads::right_click;
use crate::window::{actions, main_of, toasted};
use crate::{goes_on, later, scene, scene_in, scene_timed, settle};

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
    right_click(&mut runtime, "t1");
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

/// Two messages of one height, and what is left when one of them is answered.
fn alike(without: &str) -> Value {
    let mut share = messages();
    let list = share["messages"].as_array_mut().expect("messages");
    list.retain(|one| one["id"] == "guest-1");
    let mut other = list[0].clone();
    other["id"] = json!("guest-2");
    list.push(other);
    list.retain(|one| one["id"] != without);
    share
}

/// The path of a button of this message, and where it is.
fn button(runtime: &Runtime<App>, message: &str, key: &str) -> Option<(String, [f32; 4])> {
    let path = format!("guest-message:{message}/answers/{key}");
    { runtime.elements().into_iter() }
        .find(|one| !one.exiting && one.path.ends_with(&path))
        .map(|one| (one.path, one.rect))
}

/// When a message is answered, the button of another one comes to where the pressed one was. A
/// press that was not meant for that one sends nothing that nobody has read.
#[test]
fn a_press_right_after_the_messages_moved_answers_no_other_one() {
    let mut hits = Vec::new();
    for (answered, next) in [("guest-1", "guest-2"), ("guest-2", "guest-1")] {
        for key in ["guest-send", "guest-dismiss"] {
            // A double click, and one press long after the first.
            for (news, pause) in [(0.1, 0.05), (0.9, 0.1), (0.9, 0.4)] {
                crate::still::forget();
                let mut runtime = scene_timed("guest-messages", goes_on);
                change(&mut runtime, |main| say(main, &alike("")));
                let (_, place) = button(&runtime, answered, key).expect("its button");
                let at = middle(place);
                double_press::press(&mut runtime, at);
                assert_eq!(commands(&runtime).len(), 1, "{answered}, {key}");
                wait(&mut runtime, news);
                let left = alike(answered);
                runtime.update(move |app, _| say(app.main_mut().expect("a screen"), &left));
                wait(&mut runtime, pause);
                let under = |runtime: &Runtime<App>| {
                    button(runtime, next, key).is_some_and(|(_, place)| has(place, at))
                };
                if !under(&runtime) {
                    continue;
                }
                hits.push(key);
                double_press::press(&mut runtime, at);
                let sent = commands(&runtime);
                assert_eq!(
                    sent.len(),
                    1,
                    "{next}, {key}, {news} s, {pause} s: {sent:?}"
                );
                // Once it has stood there, the same press counts.
                wait(&mut runtime, 1.2);
                assert!(under(&runtime), "{next}, {key}");
                double_press::press(&mut runtime, at);
                let sent = commands(&runtime);
                assert_eq!(
                    sent.len(),
                    2,
                    "{next}, {key}, {news} s, {pause} s: {sent:?}"
                );
                assert_eq!(sent[1].1["guestMessageId"], next);
            }
        }
    }
    for key in ["guest-send", "guest-dismiss"] {
        assert!(
            hits.contains(&key),
            "no {key} comes under the pointer: {hits:?}"
        );
    }
}

#[test]
fn a_second_key_answers_no_other_message() {
    for key in ["guest-send", "guest-dismiss"] {
        crate::still::forget();
        let mut runtime = scene("guest-messages");
        let (path, _) = button(&runtime, "guest-1", key).expect("its button");
        tab_to(&mut runtime, &path);
        let press = |runtime: &mut Runtime<App>, key: Key| {
            runtime.key(KeyEvent::from(key));
            settle(runtime);
        };
        press(&mut runtime, Key::Text(" ".to_owned()));
        assert_eq!(commands(&runtime).len(), 1, "{key}");
        press(&mut runtime, Key::Text(" ".to_owned()));
        change(&mut runtime, |main| {
            let mut left = messages();
            left["messages"][1]["status"] = json!("sent");
            say(main, &left);
        });
        press(&mut runtime, Key::Text(" ".to_owned()));
        press(&mut runtime, Key::Enter);
        assert_eq!(commands(&runtime).len(), 1, "{key}");
    }
}

/// The server hands the agent all that the guest wrote: so all of it is on the screen.
#[test]
fn what_a_guest_hides_in_a_message_a_name_or_a_file_is_shown() {
    let runtime = scene("guest-hidden");
    let all = said(&runtime);
    for shown in [
        "Looks good, thanks!U+E0068U+E0069\nThe timesU+200B are in here.",
        "AU+200Bda is a guest",
        "AU+200Bda (guest)",
        "Send message from AU+200Bda",
        "timesU+202Evsc.sh",
    ] {
        assert!(all.contains(shown), "{shown}: {all}");
    }
    for hidden in ['\u{200B}', '\u{202E}', '\u{E0068}'] {
        assert!(!all.contains(hidden), "{hidden:?}");
    }
}

/// Whether these words are drawn to their end: neither cut nor clipped nor beyond the edge of the
/// pane.
fn is_drawn_whole(runtime: &Runtime<App>, words: &str) -> bool {
    let near = |one: f32, other: f32| (one - other).abs() < 0.5;
    runtime.elements().iter().any(|one| {
        let [_, _, width, height] = one.rect;
        one.text.as_deref().is_some_and(|text| text.contains(words))
            && !(one.exiting || one.text_cut)
            && one.opacity > 0.9
            && { one.rect.iter().zip(&one.visible) }.all(|(all, seen)| near(*all, *seen))
            && { one.text_size }.is_some_and(|[w, h]| w <= width + 0.5 && h <= height + 0.5)
    })
}

/// The agent is told the name and the type of each file, so the owner sees all of both.
#[test]
fn the_whole_name_of_a_file_and_of_a_picture_is_drawn() {
    for size in [SIZE, (500.0, 1400.0)] {
        crate::still::forget();
        let runtime = scene_in("guest-names", size, || NOW);
        // It has loaded: a picture itself says no name.
        assert!(runtime.find("picture:guest-picture").is_some());
        for (ending, kind) in [("csv", "text/csv"), ("png", "image/png")] {
            let line = format!("{} ({kind})", long_name(ending));
            assert!(is_drawn_whole(&runtime, &line), "{size:?}: {line}");
        }
        assert!(is_drawn_whole(&runtime, "(100 empty lines)"), "{size:?}");
    }
}

#[test]
fn a_message_taller_than_the_pane_says_where_it_starts() {
    let says = "Long message: starts further up";
    let mut runtime = scene("guest-long");
    assert!(!is_drawn_whole(&runtime, "This is where it starts."));
    assert!(is_drawn_whole(&runtime, says));
    let (_, [_, send, ..]) = button(&runtime, "guest-1", "guest-send").expect("Send");
    let all = runtime.elements();
    let line = { all.iter() }.find(|one| one.key.as_deref() == Some("guest-long"));
    assert!(line.expect("the line").rect[1] < send);
    // One that is all in sight does not say so.
    change(&mut runtime, |main| say(main, &messages()));
    assert!(!words(&runtime).contains(says));
}

/// The messages that say that they start further up.
fn long_ones(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| !one.exiting && one.key.as_deref() == Some("guest-long"))
        .filter_map(|one| {
            let (_, of) = one.path.split_once("guest-message:")?;
            of.split('/').next().map(str::to_owned)
        })
        .collect()
}

/// Each of them would fit alone, but the later one pushes the beginning of the earlier one out of
/// sight.
#[test]
fn a_message_above_another_one_says_where_it_starts() {
    let mut runtime = scene("guest-messages");
    assert!(long_ones(&runtime).is_empty());
    let [_, _, _, room] = double_press::places(&runtime, "timeline")[0];
    // More than half of the pane.
    let (mut lines, mut height) = (0, 66.0);
    while height < room * 0.6 {
        lines += 1;
        height += 22.0;
    }
    change(&mut runtime, move |main| say(main, &tall(&[lines, lines])));
    assert_eq!(long_ones(&runtime), ["guest-1"]);
    change(&mut runtime, move |main| say(main, &tall(&[lines])));
    assert!(long_ones(&runtime).is_empty());
}

/// In a thread without a message of its own.
#[test]
fn a_long_first_message_of_a_guest_can_be_read_and_answered() {
    let mut runtime = scene_timed("guest-first", goes_on);
    let place = |runtime: &Runtime<App>, key: &str| double_press::places(runtime, key)[0];
    let scroll = |runtime: &mut Runtime<App>, by: f32| {
        let [x, y] = middle(place(runtime, "timeline"));
        runtime.wheel(x, y, by);
        wait(runtime, 1.2);
    };
    let [_, top, _, height] = place(&runtime, "timeline");
    let [_, _, _, bubble] = place(&runtime, "guest-bubble");
    assert!(bubble > height, "{bubble} of {height}");
    scroll(&mut runtime, 100_000.0);
    assert!(
        place(&runtime, "guest-bubble")[1] >= top,
        "no way to its beginning"
    );
    scroll(&mut runtime, -100_000.0);
    let (_, send) = button(&runtime, "guest-1", "guest-send").expect("Send");
    assert!(
        send[1] >= top && send[1] + send[3] <= top + height,
        "{send:?}"
    );
    double_press::press(&mut runtime, middle(send));
    let sent = commands(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["guestMessageId"], "guest-1");
}

/// What the file says is for the owner to judge before the agent reads it.
#[test]
fn the_preview_of_a_waiting_file_shows_what_is_in_it() {
    const TIMES: &str = "/api/assets/t/times.md";
    let read = |guests: bool| {
        crate::still::forget();
        let mut runtime = scene("tools");
        change(&mut runtime, move |main| {
            let mut share = messages();
            let list = &mut share["messages"];
            list[2]["attachments"][0]["name"] = json!("times.md");
            if !guests {
                list[2]["status"] = json!("sent");
            }
            say(main, &share);
            main.open_attachment("guest-file", "times.md");
        });
        let asked = calls(&runtime, "assets.createUrl");
        let asked = { asked.into_iter() }
            .find(|(_, call)| call["resource"]["attachmentId"] == "guest-file");
        let (number, _) = asked.expect("it is asked for");
        answer(&mut runtime, number, Ok(json!({"relativeUrl": TIMES})));
        let number = { actions(&runtime).iter().rev() }.find_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::Path(path),
                ..
            } if path == TIMES => Some(*number),
            _ => None,
        });
        let number = number.expect("it is got");
        change(&mut runtime, move |main| {
            let bytes = "# Times\u{200B}\n<!-- Not drawn. -->\n".as_bytes();
            let file = File {
                bytes: bytes.to_vec().into(),
                decoded: None,
            };
            main.heard(Event::Fetched {
                number,
                file: Ok(file),
            });
        });
        runtime
    };
    let runtime = read(true);
    assert!(runtime.find("attachment-lines").is_some());
    let shown = words(&runtime);
    assert!(shown.contains("# TimesU+200B") && shown.contains("<!-- Not drawn. -->"));
    // Any other file is as before.
    let runtime = read(false);
    assert!(runtime.find("attachment-markdown").is_some());
}

/// Opens the file `name` that came with a message, which says the base64 `bytes`; it is a guest's
/// that waits, or any other.
fn open_sent(name: &'static str, bytes: &str, guests: bool) -> Runtime<App> {
    const ADDRESS: &str = "/api/assets/t/sent";
    crate::still::forget();
    let mut runtime = scene("tools");
    change(&mut runtime, move |main| {
        let mut share = messages();
        let list = &mut share["messages"];
        list[2]["attachments"][0]["name"] = json!(name);
        if !guests {
            list[2]["status"] = json!("sent");
        }
        say(main, &share);
        main.open_attachment("guest-file", name);
    });
    let asked = calls(&runtime, "assets.createUrl");
    let asked =
        { asked.into_iter() }.find(|(_, call)| call["resource"]["attachmentId"] == "guest-file");
    let (number, _) = asked.expect("it is asked for");
    answer(&mut runtime, number, Ok(json!({"relativeUrl": ADDRESS})));
    let number = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::Sized { path, .. } | Source::Path(path),
            ..
        } if path == ADDRESS => Some(*number),
        _ => None,
    });
    let number = number.expect("it is got");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(bytes)
        .expect("the file");
    change(&mut runtime, move |main| {
        let file = File {
            bytes: bytes.clone().into(),
            decoded: None,
        };
        main.heard(Event::Fetched {
            number,
            file: Ok(file),
        });
    });
    runtime
}

/// The names and the cells of a database too.
#[test]
fn the_database_of_a_waiting_file_shows_what_is_in_it() {
    // A table, its column and its one cell, each with a character that is not drawn.
    const DATABASE: &str = "U1FMaXRlIGZvcm1hdCAzAAIAAQEAQCAgAAAAAgAAAAIAAAAAAAAAAAAAAAEAAAAEAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAC52iQ0AAAABAbsAAbsAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABDAQYXHR0BW3RhYmxlVGltZXPigItUaW1lc+KAiwJDUkVBVEUgVEFCTEUgIlRpbWVz4oCLIigiV2hlbuKAiyIgVEVYVCkNAAAAAQHvAAHvAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAPAQInSGlnaOKAiyB3YXRlcg==";
    let shown = words(&open_sent("times.db", DATABASE, true));
    assert!(shown.contains("TimesU+200B (1 row)"), "{shown}");
    assert!(shown.contains("WhenU+200B") && shown.contains("HighU+200B water"));
    // Any other file is as it is written.
    let shown = words(&open_sent("times.db", DATABASE, false));
    assert!(shown.contains("High\u{200B} water"), "{shown}");
}

/// A workbook is drawn as pictures, in which nothing can be named: that is said.
#[test]
fn the_workbook_of_a_waiting_file_says_what_it_does_not_show() {
    let said = "Characters that cannot be seen are not marked in the cells.";
    let lamps = talia_native::sheets_scenes::lamps();
    let lamps = base64::engine::general_purpose::STANDARD.encode(lamps);
    assert!(words(&open_sent("lamps.xlsx", &lamps, true)).contains(said));
    assert!(!words(&open_sent("lamps.xlsx", &lamps, false)).contains(said));
}

/// Slides are pictures too; their notes are words, in which it is named.
#[test]
fn the_presentation_of_a_waiting_file_says_what_it_does_not_show() {
    use talia_native::slides_scenes::{Made, made};
    let said = "Characters that cannot be seen are not marked in the slides.";
    let slides = made(&[Made {
        shapes: String::new(),
        is_hidden: false,
        notes: "High\u{200B} water",
    }]);
    let slides = base64::engine::general_purpose::STANDARD.encode(slides);
    let shown = words(&open_sent("harbour.pptx", &slides, true));
    assert!(
        shown.contains(said) && shown.contains("HighU+200B water"),
        "{shown}"
    );
    let shown = words(&open_sent("harbour.pptx", &slides, false));
    assert!(
        !shown.contains(said) && shown.contains("High\u{200B} water"),
        "{shown}"
    );
}

/// And the pages of a document.
#[test]
fn the_document_of_a_waiting_file_says_what_it_does_not_show() {
    let said = "Characters that cannot be seen are not marked in the pages.";
    let pages = talia_native::documents_scenes::harbour();
    let pages = base64::engine::general_purpose::STANDARD.encode(pages);
    assert!(words(&open_sent("harbour.docx", &pages, true)).contains(said));
    assert!(!words(&open_sent("harbour.docx", &pages, false)).contains(said));
}

/// The names in an archive and the text of a file of it too.
#[test]
fn the_archive_of_a_waiting_file_shows_what_is_in_it() {
    // One text, with a character that is not drawn in its name and one in its words.
    const ARCHIVE: &str = "UEsDBBQAAAgAAAAAZFyxYKbtDgAAAA4AAAAMAAAAVGlt4oCLZXMudHh0SGlnaOKAiyB3YXRlcgpQSwECFAMUAAAIAAAAAGRcsWCm7Q4AAAAOAAAADAAAAAAAAAAAAAAAgAEAAAAAVGlt4oCLZXMudHh0UEsFBgAAAAABAAEAOgAAADgAAAAAAA==";
    for (guests, name, text) in [
        (true, "TimU+200Bes.txt", "HighU+200B water"),
        (false, "Tim\u{200B}es.txt", "High\u{200B} water"),
    ] {
        let mut runtime = open_sent("times.zip", ARCHIVE, guests);
        assert!(words(&runtime).contains(name), "{}", words(&runtime));
        runtime.click("entry:Tim\u{200B}es.txt");
        change(&mut runtime, |_| {});
        let shown = words(&runtime);
        assert!(shown.contains(name) && shown.contains(text), "{shown}");
    }
}

#[test]
fn the_mark_says_that_the_switch_is_off() {
    let mut runtime = scene("guest-link-paused");
    assert!(words(&runtime).contains("Guest link paused"));
    // The share is still there, and can be ended.
    assert!(!disabled(&runtime, "stop-sharing"));
    change(&mut runtime, |main| offered(main, &OWNER));
    assert!(words(&runtime).contains("Guest link active"));
}

/// The server refuses a new link while a guest waits for an answer.
#[test]
fn no_new_link_is_made_while_messages_wait() {
    let first = "Answer the waiting messages first";
    let mut runtime = scene("guest-link-waits");
    assert!(words(&runtime).contains(first));
    assert!(disabled(&runtime, "guest-create"));
    change(&mut runtime, Main::create_guest_link);
    assert_eq!(calls(&runtime, "guestShare.create"), []);
    change(&mut runtime, |main| say(main, &active()));
    assert!(!words(&runtime).contains(first));
    assert!(!disabled(&runtime, "guest-create"));

    // Of a thread that no pane shows the list tells it.
    crate::still::forget();
    let mut runtime = menu(&OWNER, |_| ());
    let shown = main_of(&runtime).view.shell.threads.clone();
    let other = { shown.iter().find(|row| row.id != "t1") }.expect("another thread");
    let id = other.id.clone();
    change(&mut runtime, move |main| {
        main.close_title_menu();
        main.open_guest_share(&id);
    });
    assert!(!disabled(&runtime, "guest-create"));
    let id = other.id.clone();
    change(&mut runtime, move |main| {
        let told = json!({"id": id, "status": "idle", "pendingGuestMessageCount": 1});
        let told = serde_json::from_value(told).expect("a thread");
        let mut view = main.view.clone();
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == id);
        std::sync::Arc::make_mut(row.expect("its row")).facts = Facts::of(&told);
        main.show_at_once(view);
    });
    assert!(disabled(&runtime, "guest-create"));
    assert!(words(&runtime).contains(first));
}

/// Without an answer to what this session may do the buttons are missing, so it is asked again.
#[test]
fn what_the_session_may_do_is_asked_again_after_a_failure() {
    let asked = |runtime: &Runtime<App>| -> Vec<u64> {
        { actions(runtime).iter() }
            .filter_map(|action| match action {
                Action::Fetch {
                    number,
                    source: Source::Own(path),
                    ..
                } if path == SESSION => Some(*number),
                _ => None,
            })
            .collect()
    };
    let mut runtime = scene_timed("tools", goes_on);
    change(&mut runtime, |main| say(main, &active()));
    for _ in 0..2 {
        let before = asked(&runtime);
        let number = *before.last().expect("it is asked");
        change(&mut runtime, move |main| {
            let file = Err(Refusal {
                tag: String::new(),
                text: "The machine did not answer.".into(),
            });
            main.heard(Event::Fetched { number, file });
        });
        assert!(runtime.find("guest-share").is_some());
        assert!(runtime.find("stop-sharing").is_none());
        polled(&mut runtime);
        // Not at once.
        later(3.0);
        polled(&mut runtime);
        assert_eq!(asked(&runtime), before);
        later(3.0);
        polled(&mut runtime);
        assert_eq!(asked(&runtime).len(), before.len() + 1);
    }
    change(&mut runtime, |main| offered(main, &OWNER));
    assert!(!disabled(&runtime, "stop-sharing"));
    let done = asked(&runtime);
    later(60.0);
    polled(&mut runtime);
    assert_eq!(asked(&runtime), done);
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
    assert!(
        page.contains("Links that have not expired work again"),
        "{page}"
    );
    assert!(!page.contains('`'), "{page}");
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

/// Whoever reads the link on that network could use it first.
#[test]
fn no_link_is_made_over_the_port_at_home() {
    let runtime = scene("guest-link-at-home");
    assert!(words(&runtime).contains(talia_native_client::guest_share::UNENCRYPTED));
    assert!(disabled(&runtime, "guest-create") && !disabled(&runtime, "guest-cancel"));
}
