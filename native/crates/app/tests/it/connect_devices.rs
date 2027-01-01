//! Devices that come in through Talia Connect: approved, denied and revoked, and told of.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::access::{After, Confirm};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server as Screen};
use talia_native::connect_devices_scenes::{heard, request, requires, snapshot, trusted};
use talia_native::{SIZE, host_with, usage_scenes};
use talia_native_client::access::{Ask, READ, Reply, WRITE};
use talia_native_client::connect::Apps;
use talia_native_client::connect_devices::SEEN_THROUGH;
use talia_native_client::connection::State;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, News, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::double_press::wait;
use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, goes_on, scene_timed, settle};

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";

fn on<T>(runtime: &mut Runtime<App>, server: &str, act: impl FnOnce(&mut Main) -> T) -> T {
    let main = if server == TOWER {
        runtime.state.scripted_aside(TOWER).expect("the tower")
    } else {
        runtime.state.main_mut().expect("the main screen")
    };
    act(main)
}

/// Everything asked of a server about devices.
fn asks(main: &Main) -> Vec<(u64, Ask)> {
    let Screen::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let asked = actions.iter().filter_map(|action| match action {
        Action::Access { number, ask } if *ask != Ask::Session => Some((*number, ask.clone())),
        _ => None,
    });
    asked.collect()
}

fn asked(runtime: &mut Runtime<App>, server: &str) -> Vec<Ask> {
    let asked = on(runtime, server, |main| asks(main));
    asked.into_iter().map(|(_, ask)| ask).collect()
}

/// Answers the last of them.
fn answer(runtime: &mut Runtime<App>, server: &str, answer: Result<Reply, Refusal>) {
    on(runtime, server, |main| {
        let (number, _) = asks(main).pop().expect("a request");
        main.heard(Event::Access { number, answer });
    });
    settle(runtime);
}

fn lost() -> Refusal {
    Refusal {
        tag: NOT_REACHED.into(),
        text: NOT_CONNECTED.into(),
    }
}

/// The titles of the messages of a server, the newest first.
fn titles(runtime: &mut Runtime<App>, server: &str) -> Vec<String> {
    let said = on(runtime, server, |main| main.notices_said());
    said.into_iter().map(|(_, title, _)| title).collect()
}

fn words(runtime: &mut Runtime<App>, server: &str) -> Vec<String> {
    let said = on(runtime, server, |main| main.notices_said());
    said.into_iter().filter_map(|(_, _, text)| text).collect()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.into_iter().any(|text| text.contains(words))
}

fn off(runtime: &Runtime<App>, key: &str) -> bool {
    let all = runtime.elements().into_iter();
    let mut found = all.filter(|one| one.key.as_deref() == Some(key));
    found.next().unwrap_or_else(|| panic!("no {key}")).disabled
}

/// Brings it into the window, lets the moment pass in which nothing is approved, and presses it.
fn press(runtime: &mut Runtime<App>, key: &str) {
    let to = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(to));
    settle(runtime);
    wait(runtime, 1.1);
    runtime.click(key);
    settle(runtime);
}

/// Presses a button of the message in front.
fn on_message(runtime: &mut Runtime<App>, key: &str) {
    let mut all = runtime.elements().into_iter().filter(|one| !one.exiting);
    let button = all.find(|one| one.key.as_deref() == Some(key) && one.path.contains("/notices"));
    runtime.click(&button.unwrap_or_else(|| panic!("no {key}")).path);
}

fn phone() -> Value {
    json!({"label": "Phone", "deviceType": "mobile", "os": "iOS", "ipAddress": "192.0.2.14"})
}

fn first() -> Value {
    request("first", "K7QF-3M2X", &phone())
}

fn second() -> Value {
    request("second", "R4TN-8W5C", &json!({"os": "Linux"}))
}

fn upserted(link: &Value) -> Value {
    json!({"type": "pairingLinkUpserted", "payload": link})
}

fn page() -> Runtime<App> {
    let mut runtime = scene_timed("access-connect", goes_on);
    settle(&mut runtime);
    runtime
}

/// The page hears of it, as over its stream.
fn listed(runtime: &mut Runtime<App>, event: &Value) {
    on(runtime, DESK, |main| main.access_event(event));
    settle(runtime);
}

/// "Desk" on the window and "Tower" beside it, watched, with this said by each.
fn machines(required: bool, desk: Value, tower: Value) -> Runtime<App> {
    let mut runtime = scene_timed("spread", goes_on);
    // The clock is noted before anything is heard.
    settle(&mut runtime);
    for (server, said) in [(DESK, desk), (TOWER, tower)] {
        on(&mut runtime, server, |main| {
            requires(main, required);
            heard(main, said);
        });
    }
    settle(&mut runtime);
    runtime
}

fn said(runtime: &mut Runtime<App>, server: &str, event: Value) {
    on(runtime, server, |main| heard(main, event));
    settle(runtime);
}

fn connection(runtime: &mut Runtime<App>, server: &str, there: bool) {
    on(runtime, server, |main| {
        let mut view = main.view.clone();
        view.connection = if there {
            State::Connected { failures: 0 }
        } else {
            State::Connecting { failures: 3 }
        };
        main.show_at_once(view);
        if there {
            let number = main.watches_devices().expect("watched");
            let news = News::Again;
            main.heard(Event::Streamed { number, news });
        }
    });
    settle(runtime);
}

#[test]
fn a_device_that_waits_is_let_in_by_its_own_row() {
    let mut runtime = page();
    assert!(shows(&runtime, "K7QF-3M2X") && shows(&runtime, "R4TN-8W5C"));
    press(&mut runtime, "approve-second-R4TN-8W5C");
    let ask = Ask::ApproveDevice {
        link: "second".into(),
    };
    assert_eq!(asked(&mut runtime, DESK), [ask]);
    // Its row waits for the answer, the other one can be pressed.
    assert!(off(&runtime, "approve-second-R4TN-8W5C"));
    assert!(!off(&runtime, "approve-first-K7QF-3M2X"));
    answer(&mut runtime, DESK, Ok(Reply::Approved(true)));
    assert!(runtime.find("waiting-second").is_none());
    assert!(runtime.find("waiting-first").is_some());

    press(&mut runtime, "deny-first-K7QF-3M2X");
    let ask = Ask::RevokeLink { id: "first".into() };
    assert_eq!(asked(&mut runtime, DESK).last(), Some(&ask));
    // What could not be sent is said, and the row is there again.
    answer(&mut runtime, DESK, Err(lost()));
    assert_eq!(titles(&mut runtime, DESK), ["Could not deny the device"]);
    assert!(!off(&runtime, "deny-first-K7QF-3M2X"));
}

/// One device is let in and its row goes: the second press of a double one lands on the next row.
#[test]
fn a_press_that_was_meant_for_what_stood_there_before_lets_nobody_in() {
    let mut runtime = page();
    press(&mut runtime, "approve-first-K7QF-3M2X");
    answer(&mut runtime, DESK, Ok(Reply::Approved(true)));
    runtime.click("approve-second-R4TN-8W5C");
    settle(&mut runtime);
    assert_eq!(asked(&mut runtime, DESK).len(), 1);
    // After a moment it is one on the row that stands there now.
    press(&mut runtime, "approve-second-R4TN-8W5C");
    assert_eq!(asked(&mut runtime, DESK).len(), 2);
}

#[test]
fn a_device_that_comes_while_the_person_presses_moves_no_row_and_takes_no_press() {
    let mut runtime = page();
    listed(
        &mut runtime,
        &upserted(&request("third", "ZZZZ-2222", &json!({}))),
    );
    // Before the ones that waited already it would stand where they stood.
    let rows = main_of(&runtime).waiting_devices().into_iter();
    let rows: Vec<_> = rows.map(|one| one.id.clone()).collect();
    assert_eq!(rows.len(), 3);
    runtime.update(|_, tx| tx.scroll_into_view("approve-first-K7QF-3M2X"));
    settle(&mut runtime);
    runtime.click("approve-first-K7QF-3M2X");
    settle(&mut runtime);
    assert_eq!(asked(&mut runtime, DESK), []);
}

/// The same request with another code is not what the person read.
#[test]
fn a_code_that_changed_is_not_approved_by_the_press_on_the_old_one() {
    let mut runtime = page();
    let other = upserted(&request("first", "OTHR-CODE", &phone()));
    listed(&mut runtime, &other);
    assert!(runtime.find("approve-first-K7QF-3M2X").is_none());
    // Without the pause after a change, which would hold back any press: the code alone decides.
    on(&mut runtime, DESK, |main| {
        main.answer_waiting_device("first", "K7QF-3M2X", true);
    });
    settle(&mut runtime);
    assert_eq!(asked(&mut runtime, DESK), []);
    assert_eq!(titles(&mut runtime, DESK), ["Request no longer waiting"]);
    // One on the new code counts.
    press(&mut runtime, "approve-first-OTHR-CODE");
    let ask = Ask::ApproveDevice {
        link: "first".into(),
    };
    assert_eq!(asked(&mut runtime, DESK), std::slice::from_ref(&ask));

    // The same for the message.
    let mut runtime = machines(true, snapshot(&[first()], &[]), snapshot(&[], &[]));
    said(&mut runtime, DESK, other);
    for (code, sent) in [("K7QF-3M2X", vec![]), ("OTHR-CODE", vec![ask])] {
        on(&mut runtime, DESK, |main| {
            main.answer_asked_device("first", code, true);
        });
        assert_eq!(asked(&mut runtime, DESK), sent, "{code}");
    }
}

#[test]
fn a_list_from_before_the_connection_broke_takes_no_press() {
    let mut runtime = page();
    let keys = [
        "approve-first-K7QF-3M2X",
        "deny-first-K7QF-3M2X",
        "revoke-trusted-phone",
    ];
    assert!(keys.iter().all(|key| !off(&runtime, key)));
    for state in [
        State::Connecting { failures: 1 },
        State::Connected { failures: 0 },
    ] {
        on(&mut runtime, DESK, |main| {
            let mut view = main.view.clone();
            view.connection = state;
            main.show_at_once(view);
        });
        settle(&mut runtime);
        // Also over the new connection, until the server has said its list again.
        assert!(keys.iter().all(|key| off(&runtime, key)));
    }
    // The new list decides: one of the two was answered elsewhere.
    listed(&mut runtime, &snapshot(&[second()], &[]));
    assert!(runtime.find("waiting-first").is_none());
    assert!(!off(&runtime, "approve-second-R4TN-8W5C"));
}

#[test]
fn a_request_that_is_over_is_gone_and_one_answered_elsewhere_is_said() {
    let mut runtime = page();
    press(&mut runtime, "approve-first-K7QF-3M2X");
    answer(&mut runtime, DESK, Ok(Reply::Approved(false)));
    assert_eq!(titles(&mut runtime, DESK), ["Request no longer waiting"]);
    assert!(runtime.find("waiting-second").is_some());
    crate::later(601.0);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert!(runtime.find("waiting-second").is_none());
}

#[test]
fn a_session_that_may_only_look_changes_nothing() {
    let mut runtime = page();
    on(&mut runtime, DESK, |main| {
        main.close_settings();
    });
    settle(&mut runtime);
    on(&mut runtime, DESK, |main| main.open_settings(Page::Access));
    settle(&mut runtime);
    on(&mut runtime, DESK, |main| {
        let Screen::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let session = actions.iter().rev().find_map(|action| match action {
            Action::Access {
                number,
                ask: Ask::Session,
            } => Some(*number),
            _ => None,
        });
        let answer = Ok(Reply::Session {
            scopes: vec![READ.to_owned()],
            policy: None,
        });
        let number = session.expect("asked");
        main.heard(Event::Access { number, answer });
        main.access_event(&snapshot(
            &[first()],
            &[trusted(
                "phone",
                "B8XA-4N7G",
                "2026-12-20T16:12:00.000Z",
                &phone(),
            )],
        ));
    });
    settle(&mut runtime);
    for key in [
        "approve-first-K7QF-3M2X",
        "deny-first-K7QF-3M2X",
        "revoke-trusted-phone",
        "connect-device-approval",
    ] {
        assert!(off(&runtime, key), "{key}");
    }
    assert!(shows(
        &runtime,
        "Your session does not have permission to manage access."
    ));
}

#[test]
fn a_server_that_does_not_know_of_them_shows_nothing() {
    let mut runtime = page();
    let mut old = snapshot(&[], &[]);
    old["payload"]
        .as_object_mut()
        .expect("a payload")
        .remove("connectDevices");
    listed(&mut runtime, &old);
    on(&mut runtime, DESK, |main| {
        let mut config = main.server_config().value().clone();
        config["settings"]
            .as_object_mut()
            .expect("settings")
            .remove("requireConnectDeviceApproval");
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(!shows(&runtime, "Talia Connect"));
    assert!(runtime.find("connect-device-approval").is_none());

    let mut runtime = machines(false, old.clone(), old);
    assert!(titles(&mut runtime, DESK).is_empty() && titles(&mut runtime, TOWER).is_empty());
}

fn changes(runtime: &mut Runtime<App>) -> Vec<(u64, Value)> {
    on(runtime, DESK, |main| {
        let Screen::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let sent = actions.iter().filter_map(|action| match action {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                Some((*number, call.payload["patch"].clone()))
            }
            _ => None,
        });
        sent.collect()
    })
}

fn saved(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let (number, _) = changes(runtime).pop().expect("a change was sent");
    on(runtime, DESK, |main| {
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn approval_is_on_before_a_device_is_revoked_that_would_come_back() {
    let mut runtime = scene_timed("access-connect-revoke", goes_on);
    settle(&mut runtime);
    let after = |runtime: &Runtime<App>| main_of(runtime).after_revoking();
    let returns = After::Returns {
        require: true,
        sure: true,
    };
    assert_eq!(after(&runtime), Some(returns));
    assert!(shows(&runtime, "can connect again on its own"));
    press(&mut runtime, "revoke-yes");
    let patch = json!({"requireConnectDeviceApproval": true});
    assert_eq!(changes(&mut runtime).last().expect("sent").1, patch);
    assert_eq!(asked(&mut runtime, DESK), []);
    // While it is on its way the question can be neither closed nor confirmed again.
    assert!(off(&runtime, "revoke-no") && off(&runtime, "revoke-yes"));

    // Not turned on: nothing is revoked, and the question says so.
    saved(&mut runtime, Err(lost()));
    assert_eq!(asked(&mut runtime, DESK), []);
    assert!(shows(&runtime, "Nothing was revoked"));

    press(&mut runtime, "revoke-yes");
    let mut settings = main_of(&runtime).server_config().settings().clone();
    settings["requireConnectDeviceApproval"] = json!(true);
    saved(&mut runtime, Ok(settings));
    let ask = Ask::RevokeTrusted {
        key: "laptop".into(),
    };
    assert_eq!(asked(&mut runtime, DESK), [ask]);
    assert!(main_of(&runtime).access_question().is_none());
    assert_eq!(main_of(&runtime).approval_required(), Some(true));
}

#[test]
fn a_device_is_revoked_alone_when_the_tick_is_taken_away() {
    let mut runtime = scene_timed("access-connect-revoke", goes_on);
    settle(&mut runtime);
    press(&mut runtime, "revoke-require-approval");
    press(&mut runtime, "revoke-yes");
    assert_eq!(asked(&mut runtime, DESK).len(), 1);
    assert!(changes(&mut runtime).is_empty());

    // With approval on there is nothing to tick, and it asks as well.
    let mut runtime = page();
    press(&mut runtime, "revoke-trusted-phone");
    assert_eq!(asked(&mut runtime, DESK), []);
    let question = main_of(&runtime).access_question().cloned();
    assert!(matches!(question, Some(Confirm::Trusted { key, .. }) if key == "phone"));
    assert_eq!(main_of(&runtime).after_revoking(), Some(After::Waits));
    assert!(runtime.find("revoke-require-approval").is_none());
    press(&mut runtime, "revoke-no");
    assert_eq!(asked(&mut runtime, DESK), []);
}

#[test]
fn a_change_of_the_switch_that_was_lost_never_reads_as_on() {
    let mut runtime = page();
    press(&mut runtime, "connect-device-approval");
    let patch = json!({"requireConnectDeviceApproval": false});
    assert_eq!(changes(&mut runtime).last().expect("sent").1, patch);
    saved(&mut runtime, Err(lost()));
    assert!(shows(&runtime, "new devices may get in"));
    // Nor in the question before a device is revoked.
    let doubtful = Some(After::Returns {
        require: true,
        sure: false,
    });
    press(&mut runtime, "revoke-trusted-phone");
    assert_eq!(main_of(&runtime).after_revoking(), doubtful);
    assert!(shows(&runtime, "It is not certain that approval"));
    assert!(runtime.find("revoke-require-approval").is_some());
    press(&mut runtime, "revoke-no");
    // The next press turns it on.
    press(&mut runtime, "connect-device-approval");
    let patch = json!({"requireConnectDeviceApproval": true});
    assert_eq!(changes(&mut runtime).last().expect("sent").1, patch);
}

#[test]
fn a_device_is_not_said_to_wait_while_the_switch_is_being_turned_off() {
    let mut runtime = page();
    press(&mut runtime, "connect-device-approval");
    press(&mut runtime, "revoke-trusted-phone");
    let returns = |sure| {
        Some(After::Returns {
            require: true,
            sure,
        })
    };
    assert_eq!(main_of(&runtime).after_revoking(), returns(false));
    // Turning it on again waits for that answer, revoking alone does not.
    assert!(off(&runtime, "revoke-yes"));
    press(&mut runtime, "revoke-require-approval");
    assert!(!off(&runtime, "revoke-yes"));
    press(&mut runtime, "revoke-require-approval");

    let mut settings = main_of(&runtime).server_config().settings().clone();
    settings["requireConnectDeviceApproval"] = json!(false);
    saved(&mut runtime, Ok(settings));
    assert_eq!(main_of(&runtime).after_revoking(), returns(true));
    assert!(shows(&runtime, "Approval for new devices is off"));
    press(&mut runtime, "revoke-yes");
    let patch = json!({"requireConnectDeviceApproval": true});
    assert_eq!(changes(&mut runtime).last().expect("sent").1, patch);
    assert_eq!(asked(&mut runtime, DESK), []);
}

#[test]
fn a_device_that_waits_on_a_server_out_of_sight_is_asked_about() {
    let mut runtime = machines(true, snapshot(&[], &[]), snapshot(&[first()], &[]));
    assert!(titles(&mut runtime, DESK).is_empty());
    let asks = ["A device wants to connect to Tower"];
    assert_eq!(titles(&mut runtime, TOWER), asks);
    let said_there = words(&mut runtime, TOWER);
    let line = "Phone \u{b7} iOS \u{b7} 192.0.2.14. Approve only if it shows code K7QF-3M2X.";
    assert_eq!(said_there, [line]);
    wait(&mut runtime, 1.1);
    on_message(&mut runtime, "action");
    settle(&mut runtime);
    let ask = Ask::ApproveDevice {
        link: "first".into(),
    };
    assert_eq!(asked(&mut runtime, TOWER), [ask]);
    assert_eq!(asked(&mut runtime, DESK), []);
    assert!(titles(&mut runtime, TOWER).is_empty());

    // What did not get there is offered again.
    answer(&mut runtime, TOWER, Err(lost()));
    assert_eq!(titles(&mut runtime, TOWER), asks);
    assert_eq!(titles(&mut runtime, DESK), ["Could not approve the device"]);
    let why = words(&mut runtime, DESK);
    assert!(why[0].starts_with("Tower: "), "{why:?}");
}

/// Another device asks just before the press: its message is where the first one's was.
#[test]
fn a_press_on_a_message_that_has_only_just_come_lets_nobody_in() {
    let mut runtime = machines(true, snapshot(&[first()], &[]), snapshot(&[], &[]));
    wait(&mut runtime, 1.1);
    on(&mut runtime, DESK, |main| heard(main, upserted(&second())));
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    assert_eq!(titles(&mut runtime, DESK).len(), 2);
    on_message(&mut runtime, "action");
    settle(&mut runtime);
    assert_eq!(asked(&mut runtime, DESK), []);
    assert_eq!(titles(&mut runtime, DESK).len(), 2);
    wait(&mut runtime, 1.1);
    on_message(&mut runtime, "action");
    settle(&mut runtime);
    let ask = Ask::ApproveDevice {
        link: "second".into(),
    };
    assert_eq!(asked(&mut runtime, DESK), [ask]);
}

#[test]
fn a_message_goes_with_its_request_and_a_closed_one_stays_away() {
    let mut runtime = machines(
        true,
        snapshot(&[first(), second()], &[]),
        snapshot(&[], &[]),
    );
    assert_eq!(titles(&mut runtime, DESK).len(), 2);
    let gone = json!({"type": "pairingLinkRemoved", "payload": {"id": "second"}});
    said(&mut runtime, DESK, gone);
    assert_eq!(titles(&mut runtime, DESK).len(), 1);
    on_message(&mut runtime, "close");
    settle(&mut runtime);
    assert!(titles(&mut runtime, DESK).is_empty());

    connection(&mut runtime, DESK, false);
    connection(&mut runtime, DESK, true);
    said(&mut runtime, DESK, snapshot(&[first()], &[]));
    assert_eq!(titles(&mut runtime, DESK), Vec::<String>::new());
    // One that nobody has seen is asked about.
    said(&mut runtime, DESK, upserted(&second()));
    assert_eq!(titles(&mut runtime, DESK).len(), 1);
    // Nothing can be answered while the server is away, nor before it has said its list again.
    connection(&mut runtime, DESK, false);
    assert!(titles(&mut runtime, DESK).is_empty());
    connection(&mut runtime, DESK, true);
    assert!(titles(&mut runtime, DESK).is_empty());
    said(&mut runtime, DESK, snapshot(&[second()], &[]));
    assert_eq!(titles(&mut runtime, DESK).len(), 1);
    // The server lets everybody in now.
    on(&mut runtime, DESK, |main| requires(main, false));
    settle(&mut runtime);
    assert!(titles(&mut runtime, DESK).is_empty());
}

fn came(key: &str, at: &str) -> Value {
    trusted(key, "B8XA-4N7G", at, &phone())
}

const BEFORE: &str = "2026-12-20T16:00:00.000Z";
const AFTER: &str = "2026-12-21T11:59:00.000Z";

#[test]
fn one_message_tells_of_a_device_on_two_servers_and_only_once() {
    let old = snapshot(&[], &[came("old", BEFORE)]);
    let mut runtime = machines(false, old.clone(), old);
    // What was there when this app first looked is not new.
    assert!(titles(&mut runtime, DESK).is_empty());

    let new = snapshot(&[], &[came("new", AFTER), came("old", BEFORE)]);
    said(&mut runtime, TOWER, new.clone());
    assert_eq!(
        titles(&mut runtime, DESK),
        ["New device signed in to Tower"]
    );
    said(&mut runtime, DESK, new.clone());
    assert_eq!(
        titles(&mut runtime, DESK),
        ["New device signed in to 2 environments"]
    );
    assert!(titles(&mut runtime, TOWER).is_empty());
    let line =
        "Phone \u{b7} iOS \u{b7} 192.0.2.14 connected through Talia Connect. Not you? Review it.";
    assert_eq!(words(&mut runtime, DESK), [line]);

    // It stays over a break of the connection, and does not come twice.
    connection(&mut runtime, TOWER, false);
    connection(&mut runtime, TOWER, true);
    said(&mut runtime, TOWER, new.clone());
    assert_eq!(titles(&mut runtime, DESK).len(), 1);
    on_message(&mut runtime, "close");
    settle(&mut runtime);
    assert!(titles(&mut runtime, DESK).is_empty());
    connection(&mut runtime, TOWER, false);
    connection(&mut runtime, TOWER, true);
    said(&mut runtime, TOWER, new);
    assert!(titles(&mut runtime, DESK).is_empty());

    // One that was revoked and came back is told of again.
    let back = snapshot(&[], &[came("new", "2026-12-21T11:59:30.000Z")]);
    said(&mut runtime, TOWER, back);
    assert_eq!(titles(&mut runtime, DESK).len(), 1);
    // And is not any more once it is gone.
    said(&mut runtime, TOWER, snapshot(&[], &[]));
    assert!(titles(&mut runtime, DESK).is_empty());
}

#[test]
fn review_leads_to_the_settings_of_that_server() {
    let old = snapshot(&[], &[came("old", BEFORE)]);
    let mut runtime = machines(false, old.clone(), old);
    said(&mut runtime, TOWER, snapshot(&[], &[came("new", AFTER)]));
    wait(&mut runtime, 1.1);
    on_message(&mut runtime, "action");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Access));
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    assert!(titles(&mut runtime, DESK).is_empty());
}

#[test]
fn a_server_that_asks_first_tells_of_nobody_it_was_told_to_let_in() {
    let old = snapshot(&[], &[came("old", BEFORE)]);
    let mut runtime = machines(true, old.clone(), old);
    said(&mut runtime, DESK, snapshot(&[], &[came("new", AFTER)]));
    assert!(titles(&mut runtime, DESK).is_empty());
    // Nor later, when it asks nobody any more.
    on(&mut runtime, DESK, |main| requires(main, false));
    settle(&mut runtime);
    assert!(titles(&mut runtime, DESK).is_empty());
}

#[test]
fn a_session_that_may_not_manage_access_is_told_of_nothing() {
    let mut runtime = scene_timed("spread", goes_on);
    settle(&mut runtime);
    on(&mut runtime, DESK, |main| {
        requires(main, true);
        usage_scenes::session_with(main, &[READ]);
        assert_eq!(main.watches_devices(), None);
        requires(main, true);
        usage_scenes::session_with(main, &[READ, WRITE]);
        assert!(main.watches_devices().is_some());
        // The next connection may have fewer rights.
        requires(main, true);
        usage_scenes::session_with(main, &[WRITE]);
        assert_eq!(main.watches_devices(), None);
    });
}

fn started(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

/// A device asks a real server, as Talia Connect would have it ask.
fn waits_at(home: &Home) {
    const ASK: &str = "import sqlite3, sys, datetime
now = datetime.datetime.now(datetime.timezone.utc)
at = lambda minutes: (now + datetime.timedelta(minutes=minutes)).strftime('%Y-%m-%dT%H:%M:%S.000Z')
base = sqlite3.connect(sys.argv[1], timeout=20)
base.execute('''insert into auth_pairing_links (id, credential, method, scopes, subject,
    proof_key_thumbprint, requires_connect_approval, requested_client_json, created_at, expires_at)
    values ('asks', 'EXAMPLECODE2', 'one-time-token', '[\"access:read\"]', 'cloud-connect',
    'made-up-thumbprint-of-a-key', 1, '{\"label\": \"Example phone\", \"deviceType\": \"mobile\"}',
    ?, ?)''', (at(-1), at(9)))
base.commit()";
    let database = home.path().join("base/userdata/statev2.sqlite");
    let done = std::process::Command::new("python3")
        .args(["-I", "-c", ASK])
        .arg(database)
        .output()
        .expect("python3");
    assert!(done.status.success(), "{done:?}");
}

#[test]
fn a_real_server_lets_a_device_in_and_revokes_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let link = server.pairing_url.clone();
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let mut runtime = started(&store);
    runtime.click("link");
    enter(&mut runtime, &link);
    let access = |runtime: &mut Runtime<App>| {
        until(runtime, "the server", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.approval_required().is_some())
        });
        on(runtime, DESK, |main| main.open_settings(Page::Access));
        until(runtime, "the list", |runtime| {
            main_of(runtime).access_fresh() && main_of(runtime).may(WRITE) == Some(true)
        });
    };
    access(&mut runtime);
    // Off by default.
    assert_eq!(main_of(&runtime).approval_required(), Some(false));
    let press = |runtime: &mut Runtime<App>, key: &str| {
        let to = key.to_owned();
        runtime.update(move |_, tx| tx.scroll_into_view(to));
        settle(runtime);
        runtime.click(key);
    };
    press(&mut runtime, "connect-device-approval");
    until(&mut runtime, "approval to be on", |runtime| {
        main_of(runtime).approval_required() == Some(true)
    });
    drop(runtime);

    waits_at(&home);
    let mut runtime = started(&store);
    let asks = |runtime: &Runtime<App>| {
        let said = runtime.state.main().map(Main::notices_said);
        let mut said = said.into_iter().flatten();
        said.any(|(_, title, _)| title.starts_with("A device wants to connect to "))
    };
    until(&mut runtime, "the question", asks);
    assert!(shows(
        &runtime,
        "Example phone. Approve only if it shows code"
    ));
    access(&mut runtime);
    let main = main_of(&runtime);
    let waits = main.waiting_devices();
    let key = format!("approve-asks-{}", waits.first().expect("it waits").code);
    wait(&mut runtime, 1.1);
    press(&mut runtime, &key);
    until(&mut runtime, "the device to be trusted", |runtime| {
        let main = main_of(runtime);
        let trusted = main.trusted_devices().unwrap_or_default().len();
        trusted == 1 && main.waiting_devices().is_empty() && !asks(runtime)
    });

    press(&mut runtime, "revoke-trusted-made-up-thumbprint-of-a-key");
    until(
        &mut runtime,
        "the question before it is revoked",
        |runtime| runtime.find("revoke-yes").is_some(),
    );
    crate::threads::wait_out_a_double_click(&mut runtime);
    runtime.click("revoke-yes");
    until(&mut runtime, "the device to be gone", |runtime| {
        main_of(runtime)
            .trusted_devices()
            .is_some_and(<[_]>::is_empty)
    });
    // The person let it in: it is not told of as one that came by itself.
    let said = main_of(&runtime).notices_said();
    assert!(said.is_empty(), "{said:?}");
    drop(runtime);
    // Which is kept for the next start.
    let kept = store.device().value(SEEN_THROUGH);
    let mut kept = kept.as_object().into_iter().flatten();
    assert!(kept.any(|(_, at)| at.as_i64().is_some_and(|at| at > 0)));
    tokio.block_on(server.kill());
}

fn signed_out() -> Apps {
    Apps {
        confirmed: true,
        ended: vec!["gone".to_owned()],
    }
}

/// The app of a lost computer was signed out in the browser: every machine this app may manage is
/// told to forget its key, by itself and once.
#[test]
fn a_signed_out_app_is_taken_off_every_machine_this_one_may_manage() {
    let gone = || Ask::RevokeTrusted { key: "gone".into() };
    let ended = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| app.knows_apps_scripted(Some(signed_out())));
        settle(runtime);
    };
    let mut runtime = machines(true, snapshot(&[], &[]), snapshot(&[], &[]));
    assert_eq!(asked(&mut runtime, DESK), []);
    ended(&mut runtime);
    // Not in their lists: it may have been paired by a link.
    assert_eq!(asked(&mut runtime, DESK), [gone()]);
    assert_eq!(asked(&mut runtime, TOWER), [gone()]);
    answer(&mut runtime, DESK, Ok(Reply::Revoked(false)));
    answer(&mut runtime, TOWER, Err(lost()));
    settle(&mut runtime);
    assert_eq!(asked(&mut runtime, DESK).len(), 1);
    assert_eq!(asked(&mut runtime, TOWER).len(), 1, "not over and over");
    // Nobody is told of what nobody asked for here.
    assert!(titles(&mut runtime, DESK).is_empty() && titles(&mut runtime, TOWER).is_empty());

    // It came in once more, with what it had begun before.
    let came = trusted("gone", "B8XA-4N7G", "2026-12-20T16:12:00.000Z", &phone());
    said(&mut runtime, DESK, snapshot(&[], &[came]));
    assert_eq!(asked(&mut runtime, DESK), [gone(), gone()]);
}

#[test]
fn a_machine_that_cannot_forget_an_app_is_not_asked_to() {
    let mut old = snapshot(&[], &[]);
    old["payload"]
        .as_object_mut()
        .expect("a payload")
        .remove("connectDevices");
    let mut runtime = machines(true, old, snapshot(&[], &[]));
    // The tower's list is one from before its connection broke.
    connection(&mut runtime, TOWER, false);
    runtime.update(|app, _| app.knows_apps_scripted(Some(signed_out())));
    settle(&mut runtime);
    assert_eq!(asked(&mut runtime, DESK), []);
    assert_eq!(asked(&mut runtime, TOWER), []);
}
