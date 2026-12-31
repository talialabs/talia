//! The switch "Talia Connect" of a machine. The machine's answers are made up; the sign-in is that
//! of a stand-in on this computer.

use std::sync::atomic::Ordering;

use rune::{Runtime, clipboard};
use serde_json::Value;

use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::connect_switch_scenes::{
    asked, at_home, holds, linked, may_everything, no_place, not_given, says, told, unlinked,
    unlinked_for,
};
use talia_native_client::connect::{Ask, Control, Failure, Heard, LinkStep, Told};
use talia_native_client::connection::State;
use talia_native_client::{Action, Event};

use crate::connect::Stage;
use crate::server::until;
use crate::window::{actions, main_of};
use crate::{FRAME, dimmed_once, goes_on, later, scene_timed, settle};

const SWITCH: &str = "talia-connect";
const SETTINGS: &str = "talia-connect-settings";
const APPROVAL: &str = "connect-device-approval";

/// One of the person's own, linked with the service of this app.
fn ours(stage: &Stage) -> Value {
    let mut state = linked();
    state["relayUrl"] = Value::from(stage.there.service.as_str());
    state
}

/// The page, with somebody signed in, and a machine that stands so.
fn page(stage: &Stage, state: &Value) -> Runtime<App> {
    let mut runtime = without(stage, state);
    press(&mut runtime, "connect-sign-in");
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the sign-in", |runtime| {
        runtime.state.connect_who().is_some()
    });
    settle(&mut runtime);
    // The press that led to the sign-in has gone on: it is answered, and nothing is under way.
    end(&mut runtime, Told::Done(Ok(None)), state);
    runtime
}

/// The same with nobody signed in.
fn without(stage: &Stage, state: &Value) -> Runtime<App> {
    // The account's list is empty: what is in it would become a server of this app.
    stage.there.unlinked.store(true, Ordering::SeqCst);
    let mut runtime = scene_timed("connect-switch-signed-out", goes_on);
    stage.give_account(&mut runtime);
    until(&mut runtime, "the files", |runtime| {
        runtime.find("connect-sign-in").is_some()
    });
    state_is(&mut runtime, state);
    runtime
}

fn state_is(runtime: &mut Runtime<App>, state: &Value) {
    later(31.0);
    settle(runtime);
    says(runtime.state.main_mut().expect("the main screen"), state);
    settle(runtime);
}

/// The press has ended, and the machine says how it stands since.
fn end(runtime: &mut Runtime<App>, done: Told, state: &Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, done);
    settle(runtime);
    says(runtime.state.main_mut().expect("the main screen"), state);
    settle(runtime);
}

fn presses(runtime: &mut Runtime<App>) -> Vec<bool> {
    let main = runtime.state.main_mut().expect("the main screen");
    let asked = asked(main).into_iter();
    asked.filter_map(|(_, switch)| switch).collect()
}

/// The last thing that was asked about the link, as it is written in a log.
fn last_asked(runtime: &Runtime<App>) -> String {
    let mut asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Connect { ask, .. } => Some(format!("{ask:?}")),
        _ => None,
    });
    asked.next_back().expect("a question")
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.any(|text| text.contains(words))
}

/// Whether it is on, and whether it can be pressed. None when there is no switch.
fn switch(runtime: &Runtime<App>) -> Option<(bool, bool)> {
    let all = runtime.elements().into_iter();
    let mut drawn = all.filter(|one| one.key.as_deref() == Some(SWITCH));
    let drawn = drawn.next().map(|one| !one.disabled);
    let row = main_of(runtime).connect_row().expect("a row");
    let Control::Switch { on, ready } = row.control else {
        assert_eq!(drawn, None);
        return None;
    };
    assert_eq!(drawn, Some(ready));
    Some((on, ready))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    let to = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(to));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

fn titles(runtime: &mut Runtime<App>) -> Vec<String> {
    let main = runtime.state.main_mut().expect("the main screen");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

const ON: Option<(bool, bool)> = Some((true, true));
const OFF: Option<(bool, bool)> = Some((false, true));
/// It may be open, and nothing can be pressed.
const HELD: Option<(bool, bool)> = Some((true, false));

#[test]
fn the_switch_links_the_machine_and_says_what_happens() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    let before = presses(&mut runtime).len();
    assert_eq!(switch(&runtime), OFF);
    // Whether new devices wait can be said before there is a tunnel that lets them in.
    assert!(runtime.find(APPROVAL).is_some());

    press(&mut runtime, SWITCH);
    assert_eq!(switch(&runtime), HELD);
    assert!(runtime.find(APPROVAL).is_some());
    dimmed_once(&runtime, SWITCH);
    assert_eq!(presses(&mut runtime)[before..], [true]);
    runtime.state.press_connect_switch(true);
    runtime.state.press_connect_switch(false);
    settle(&mut runtime);
    assert_eq!(presses(&mut runtime).len(), before + 1, "a press too many");

    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Step(LinkStep::Opening));
    settle(&mut runtime);
    assert!(shows(&runtime, LinkStep::Opening.words()));

    // The page is closed before the end, which is said all the same.
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    end(&mut runtime, Told::Done(Ok(None)), &ours(&stage));
    assert_eq!(titles(&mut runtime)[0], "Talia Connect linked");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Access);
    settle(&mut runtime);
    // On, and what this session may do is asked again.
    assert_eq!(switch(&runtime), HELD);
    let main = runtime.state.main_mut().expect("the main screen");
    may_everything(main, "remote-reachable");
    settle(&mut runtime);
    assert_eq!(switch(&runtime), ON);
    assert!(shows(&runtime, "Tunnel connected · 4 connections · QUIC"));
    assert!(runtime.find(APPROVAL).is_some());

    press(&mut runtime, SWITCH);
    // It is open until the machine has said that it is not.
    assert_eq!(switch(&runtime), HELD);
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Done(Ok(None)));
    settle(&mut runtime);
    assert_eq!(switch(&runtime), HELD);
    let main = runtime.state.main_mut().expect("the main screen");
    says(main, &unlinked());
    settle(&mut runtime);
    assert_eq!(switch(&runtime), OFF);
    assert_eq!(titles(&mut runtime)[0], "Talia Connect unlinked");
}

/// How far the knob is from the left edge of its track.
fn knob(runtime: &Runtime<App>) -> f32 {
    let all = runtime.elements();
    let track = all
        .iter()
        .position(|one| one.key.as_deref() == Some(SWITCH));
    let track = track.expect("the switch");
    let knob = all.iter().rfind(|one| one.parent == Some(track));
    knob.expect("the knob").rect[0] - all[track].rect[0]
}

#[test]
fn the_knob_goes_with_the_switch() {
    const LEFT: f32 = 2.0;
    const RIGHT: f32 = 14.0;
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    assert_eq!(knob(&runtime), LEFT);
    press(&mut runtime, SWITCH);
    assert_eq!((switch(&runtime), knob(&runtime)), (HELD, RIGHT));
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Step(LinkStep::Opening));
    settle(&mut runtime);
    assert_eq!((switch(&runtime), knob(&runtime)), (HELD, RIGHT));
    end(&mut runtime, Told::Done(Ok(None)), &ours(&stage));
    let main = runtime.state.main_mut().expect("the main screen");
    may_everything(main, "remote-reachable");
    settle(&mut runtime);
    assert_eq!((switch(&runtime), knob(&runtime)), (ON, RIGHT));
    // Off again, as the machine says it by itself.
    state_is(&mut runtime, &unlinked());
    assert_eq!((switch(&runtime), knob(&runtime)), (OFF, LEFT));
}

#[test]
fn why_it_failed_stands_in_the_row() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    press(&mut runtime, SWITCH);
    end(&mut runtime, Told::Done(Err(no_place())), &unlinked());
    assert_eq!(switch(&runtime), OFF);
    assert_eq!(titles(&mut runtime)[0], "Could not update Talia Connect");
    assert!(shows(&runtime, "its 5 machines, which"));
    // It stays for as long as the machine stands so, and goes when somebody linked it elsewhere.
    state_is(&mut runtime, &unlinked());
    assert!(runtime.find("talia-connect-note").is_some());
    state_is(&mut runtime, &ours(&stage));
    assert!(!shows(&runtime, "its 5 machines, which"));
    assert!(runtime.find(SETTINGS).is_none());

    // One goes first on the page of the account.
    state_is(&mut runtime, &unlinked());
    press(&mut runtime, SWITCH);
    end(&mut runtime, Told::Done(Err(no_place())), &unlinked());
    press(&mut runtime, SETTINGS);
    let main = main_of(&runtime);
    assert_eq!(main.settings_page(), Some(Page::Connect));
}

#[test]
fn that_the_account_may_list_it_still_stays_in_the_row() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    state_is(&mut runtime, &ours(&stage));
    // The service does not say either which machines it lists.
    let list = "/v1/environments";
    let silent = (500, serde_json::json!({}));
    let instead = || stage.there.instead.lock().expect("the answers");
    instead().insert(list.to_owned(), silent);
    press(&mut runtime, SWITCH);
    let words = "Talia Connect may still list this machine.";
    let failure = Failure {
        words: words.to_owned(),
        listed: true,
        full: None,
        ..no_place()
    };
    // The machine is not heard of for a while, and then it is off. The account is as it was.
    end(
        &mut runtime,
        Told::Done(Err(failure.clone())),
        &ours(&stage),
    );
    state_is(&mut runtime, &unlinked());
    state_is(&mut runtime, &unlinked());
    assert_eq!(switch(&runtime), OFF);
    assert!(shows(&runtime, words));
    press(&mut runtime, SWITCH);
    end(&mut runtime, Told::Done(Ok(None)), &ours(&stage));
    assert!(!shows(&runtime, words));

    // It goes too when the account's list has come and the machine is not in it.
    let asked = stage.there.count(list);
    press(&mut runtime, SWITCH);
    end(&mut runtime, Told::Done(Err(failure)), &unlinked());
    until(&mut runtime, "a question for the list", |_| {
        stage.there.count(list) > asked
    });
    assert!(shows(&runtime, words));
    assert!(runtime.find(SETTINGS).is_some());
    instead().clear();
    crate::connect::asks_again(&mut runtime);
    until(&mut runtime, "the list", |runtime| !shows(runtime, words));
}

#[test]
fn a_link_with_another_service_cannot_be_switched() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    state_is(&mut runtime, &linked());
    assert_eq!(switch(&runtime), None);
    assert!(shows(&runtime, "linked with another service"));
    state_is(&mut runtime, &ours(&stage));
    assert_eq!(switch(&runtime), ON);
}

#[test]
fn a_machine_that_is_away_is_not_said_to_be_off() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    assert_eq!(switch(&runtime), OFF);
    let connection = |runtime: &mut Runtime<App>, connection: State| {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
        settle(runtime);
    };
    connection(&mut runtime, State::Connecting { failures: 3 });
    assert_eq!(switch(&runtime), None);
    assert!(shows(&runtime, "Not known"));
    // It is asked at once when it is back.
    connection(&mut runtime, State::Connected { failures: 0 });
    let main = runtime.state.main_mut().expect("the main screen");
    says(main, &ours(&stage));
    settle(&mut runtime);
    assert_eq!(switch(&runtime), ON);
}

#[test]
fn without_a_sign_in_the_switch_leads_there_and_goes_on() {
    let stage = Stage::new();
    let mut runtime = without(&stage, &unlinked());
    assert_eq!(switch(&runtime), None);
    press(&mut runtime, "connect-sign-in");
    until(&mut runtime, "the way out", |runtime| {
        runtime.find("connect-sign-in-cancel").is_some()
    });
    // Given up: nothing is linked, now or later.
    press(&mut runtime, "connect-sign-in-cancel");
    until(&mut runtime, "the end", |runtime| {
        runtime.find("connect-sign-in").is_some()
    });
    assert_eq!(presses(&mut runtime), Vec::<bool>::new());
    // Its page, if it was opened by then.
    runtime.take_url_requests();

    press(&mut runtime, "connect-sign-in");
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the sign-in", |runtime| {
        runtime.state.connect_who().is_some()
    });
    runtime.frame(FRAME);
    // Once, although it was asked for twice.
    assert_eq!(presses(&mut runtime), [true]);

    // Whoever signs out can still close the tunnel.
    end(&mut runtime, Told::Done(Ok(None)), &ours(&stage));
    runtime.state.sign_out_of_connect();
    settle(&mut runtime);
    assert_eq!(switch(&runtime), ON);
    assert!(shows(&runtime, "You are not signed in"));
    press(&mut runtime, SWITCH);
    assert_eq!(presses(&mut runtime), [true, false]);
}

const HOLD: &str = "hold-webhooks";

/// Whether webhooks are held, and whether that can be changed. None when there is no switch.
fn holding(runtime: &Runtime<App>) -> Option<(bool, bool)> {
    let mut all = runtime.elements().into_iter();
    let drawn = all.find(|one| one.key.as_deref() == Some(HOLD));
    let row = main_of(runtime).hold_row().map(|row| (row.on, row.ready));
    assert_eq!(drawn.map(|one| !one.disabled), row.map(|(_, ready)| ready));
    row
}

/// What came of the last press on it.
fn held(runtime: &mut Runtime<App>, done: Result<Value, Failure>) {
    let main = runtime.state.main_mut().expect("the main screen");
    let (number, _) = *holds(main).last().expect("a press");
    let done = done.map(|state| serde_json::from_value(state).expect("a state"));
    let heard = Heard::Held(done);
    main.heard(Event::Connect { number, heard });
    settle(runtime);
}

fn held_presses(runtime: &Runtime<App>) -> Vec<bool> {
    let all = holds(main_of(runtime)).into_iter();
    all.map(|(_, on)| on).collect()
}

#[test]
fn webhooks_are_held_for_a_machine_with_a_tunnel() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    assert_eq!(holding(&runtime), None);
    // A server of before does not know of it.
    let mut older = ours(&stage);
    let fields = older.as_object_mut().expect("a state");
    fields.remove("holdWebhooksWhileOffline");
    state_is(&mut runtime, &older);
    assert_eq!(holding(&runtime), None);
    state_is(&mut runtime, &ours(&stage));
    assert_eq!(holding(&runtime), OFF);
    let before = presses(&mut runtime);

    press(&mut runtime, HOLD);
    assert_eq!(held_presses(&runtime), [true]);
    // One change at a time, of either switch.
    assert_eq!(holding(&runtime), HELD);
    assert_eq!(switch(&runtime), HELD);
    runtime.state.main_mut().expect("it").hold_webhooks(false);
    runtime.state.press_connect_switch(false);
    settle(&mut runtime);
    assert_eq!(held_presses(&runtime), [true]);
    assert_eq!(presses(&mut runtime), before);

    let mut on = ours(&stage);
    on["holdWebhooksWhileOffline"] = Value::from(true);
    held(&mut runtime, Ok(on.clone()));
    assert_eq!(holding(&runtime), ON);
    assert_eq!(titles(&mut runtime)[0], "Webhooks held while offline");
    press(&mut runtime, HOLD);
    held(&mut runtime, Ok(ours(&stage)));
    assert_eq!(holding(&runtime), OFF);
    assert_eq!(titles(&mut runtime)[0], "Webhooks no longer held");

    // It stays as pressed until the machine has said how it stands.
    press(&mut runtime, HOLD);
    held(&mut runtime, Err(no_place()));
    assert_eq!(titles(&mut runtime)[0], "Could not update Talia Connect");
    assert_eq!(holding(&runtime), HELD);
    says(
        runtime.state.main_mut().expect("the main screen"),
        &ours(&stage),
    );
    settle(&mut runtime);
    assert_eq!(holding(&runtime), OFF);
    assert_eq!(held_presses(&runtime), [true, false, true]);
}

const AT_HOME: &str = "account-devices-at-home";

/// The same as [`holding`] of "Local network access".
fn let_in(runtime: &Runtime<App>) -> Option<(bool, bool)> {
    let mut all = runtime.elements().into_iter();
    let drawn = all.find(|one| one.key.as_deref() == Some(AT_HOME));
    let row = { main_of(runtime).at_home_row() }.map(|row| (row.on, row.ready));
    assert_eq!(drawn.map(|one| !one.disabled), row.map(|(_, ready)| ready));
    row
}

#[test]
fn the_devices_of_the_account_are_let_in_at_home_by_a_switch_that_is_off_at_first() {
    let stage = Stage::new();
    // A server of before, or one that was told where to listen, does not say it.
    let mut runtime = page(&stage, &unlinked());
    state_is(&mut runtime, &ours(&stage));
    assert_eq!(let_in(&runtime), None);
    let state = |on: bool| {
        let mut state = ours(&stage);
        state["accountDevicesAtHome"] = Value::from(on);
        let open = on.then(|| Value::from("http://192.168.1.20:3773"));
        state["homeAddresses"] = Value::from_iter(open);
        state
    };
    state_is(&mut runtime, &state(false));
    assert_eq!(let_in(&runtime), OFF);
    assert!(shows(&runtime, "nothing encrypts") && shows(&runtime, "a company VPN"));

    let presses = |runtime: &Runtime<App>| -> Vec<bool> {
        let all = at_home(main_of(runtime)).into_iter();
        all.map(|(_, on)| on).collect()
    };
    let answer = |runtime: &mut Runtime<App>, done: Result<Value, Failure>| {
        let main = runtime.state.main_mut().expect("the main screen");
        let (number, _) = *at_home(main).last().expect("a press");
        let done = done.map(|state| serde_json::from_value(state).expect("a state"));
        let heard = Heard::Held(done);
        main.heard(Event::Connect { number, heard });
        settle(runtime);
    };
    press(&mut runtime, AT_HOME);
    assert_eq!(presses(&runtime), [true]);
    // One change at a time, of all three.
    assert_eq!(let_in(&runtime), HELD);
    assert_eq!(holding(&runtime), Some((false, false)));
    assert_eq!(switch(&runtime), HELD);
    answer(&mut runtime, Ok(state(true)));
    assert_eq!(let_in(&runtime), ON);
    assert!(shows(&runtime, "192.168.1.20:3773"));
    assert_eq!(titles(&mut runtime)[0], "Local network access is on");

    // A second press gives back what was there.
    press(&mut runtime, AT_HOME);
    answer(&mut runtime, Ok(state(false)));
    assert_eq!(let_in(&runtime), OFF);
    assert_eq!(titles(&mut runtime)[0], "Local network access is off");
    assert_eq!(presses(&runtime), [true, false]);
    press(&mut runtime, AT_HOME);
    answer(&mut runtime, Err(no_place()));
    assert_eq!(titles(&mut runtime)[0], "Could not update Talia Connect");
    assert_eq!(held_presses(&runtime), Vec::<bool>::new());
}

#[test]
fn how_many_tunnels_are_in_use_stands_at_the_switch_before_a_press() {
    let stage = Stage::new();
    let runtime = without(&stage, &unlinked());
    assert!(!shows(&runtime, "tunnels in use"), "nobody is signed in");
    drop(runtime);
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    until(&mut runtime, "what the service says", |runtime| {
        shows(runtime, "0 of 5 tunnels in use")
    });
    assert!(!shows(&runtime, "Manage tunnels"), "there is room");

    let mut runtime = scene_timed("connect-switch-no-room", goes_on);
    settle(&mut runtime);
    assert!(shows(&runtime, "5 of 5 tunnels in use"));
    assert!(shows(&runtime, "Manage tunnels"));
    press(&mut runtime, SETTINGS);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Connect));

    // After a press that failed for that, the way there stands under its words alone.
    let mut runtime = scene_timed("connect-switch-full", goes_on);
    settle(&mut runtime);
    assert!(shows(&runtime, "5 of 5 tunnels in use"));
    assert!(!shows(&runtime, "Manage tunnels"));
    assert!(runtime.find(SETTINGS).is_some());
}

const COMMAND: &str = "talia-connect-command";
const LINE: &str = "~/.local/share/talia-app/talia connect";

fn text_of(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))?.text
}

#[test]
fn a_machine_that_was_paired_without_the_right_has_the_switch() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked_for("press"));
    assert_eq!(switch(&runtime), OFF);
    assert!(runtime.find(COMMAND).is_none());
    let before = presses(&mut runtime).len();
    press(&mut runtime, SWITCH);
    assert_eq!(presses(&mut runtime)[before..], [true]);

    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Step(LinkStep::Allowing));
    settle(&mut runtime);
    assert!(shows(&runtime, LinkStep::Allowing.words()));
    assert_eq!(switch(&runtime), HELD);
    // The row says why it failed, and it can be pressed again.
    let done = Told::Done(Err(not_given()));
    end(&mut runtime, done, &unlinked_for("press"));
    assert!(shows(
        &runtime,
        "Could not switch Talia Connect on: The server did not"
    ));
    assert_eq!(switch(&runtime), OFF);
}

const YES: &str = "talia-connect-unencrypted";
const HOME: &str = "http://192.168.1.20:3773";

/// The address that the last press says yes to.
fn yes_to(runtime: &Runtime<App>) -> Option<String> {
    let mut asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Connect {
            ask: Ask::Switch { unencrypted, .. },
            ..
        } => Some(unencrypted.clone()),
        _ => None,
    });
    asked.next_back().expect("a press")
}

#[test]
fn over_a_way_that_is_not_encrypted_the_row_asks_before_it_goes_on() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    let before = presses(&mut runtime).len();
    press(&mut runtime, SWITCH);
    assert!(runtime.find(YES).is_none());
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Unencrypted(HOME.into()));
    settle(&mut runtime);
    // It is off, and says why and where. Nothing goes on by itself.
    assert!(shows(&runtime, "the machine at 192.168.1.20."));
    assert_eq!(switch(&runtime), OFF);
    assert!(shows(&runtime, "Others in this network could read along"));
    assert_eq!(presses(&mut runtime)[before..], [true]);

    press(&mut runtime, YES);
    assert_eq!(switch(&runtime), HELD);
    assert!(runtime.find(YES).is_none());
    assert_eq!(presses(&mut runtime)[before..], [true, true]);
    assert_eq!(last_asked(&runtime), "Switch(true, unencrypted)");
    assert_eq!(yes_to(&runtime).as_deref(), Some(HOME));
    // The client goes over another one by now: the row asks again, and the yes is to that one.
    let other = "http://192.168.1.21:3773";
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Unencrypted(other.into()));
    settle(&mut runtime);
    assert_eq!(switch(&runtime), OFF);
    assert!(shows(&runtime, "the machine at 192.168.1.21."));
    press(&mut runtime, YES);
    assert_eq!(yes_to(&runtime).as_deref(), Some(other));
    end(&mut runtime, Told::Done(Err(no_place())), &unlinked());
    let main = runtime.state.main_mut().expect("the main screen");
    may_everything(main, "remote-reachable");
    settle(&mut runtime);

    // The yes was for that one: the next press asks again.
    press(&mut runtime, SWITCH);
    assert_eq!(last_asked(&runtime), "Switch(true)");
    // Whoever has left the page hears that it is not on.
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, Told::Unencrypted(HOME.into()));
    settle(&mut runtime);
    assert_eq!(titles(&mut runtime)[0], "Talia Connect is not on yet");
}

/// So a sign-in of `talia auth session issue`, among others.
#[test]
fn where_it_cannot_be_switched_the_row_has_the_command_to_copy() {
    let stage = Stage::new();
    let mut runtime = page(&stage, &unlinked());
    state_is(&mut runtime, &unlinked_for("never"));
    assert_eq!(switch(&runtime), None);
    assert!(shows(&runtime, "run this in a terminal"));
    assert_eq!(text_of(&runtime, COMMAND).as_deref(), Some(LINE));
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "talia-connect-command-copy");
    let copied = board.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some(LINE));

    // While it stands the machine is asked every five seconds, and the switch comes by itself.
    let asks = |runtime: &mut Runtime<App>| {
        asked(runtime.state.main_mut().expect("the main screen")).len()
    };
    let before = asks(&mut runtime);
    later(4.0);
    settle(&mut runtime);
    assert_eq!(asks(&mut runtime), before);
    later(1.5);
    settle(&mut runtime);
    assert_eq!(asks(&mut runtime), before + 1);
    let main = runtime.state.main_mut().expect("the main screen");
    says(main, &ours(&stage));
    settle(&mut runtime);
    assert_eq!(switch(&runtime), ON);
    assert!(runtime.find(COMMAND).is_none());
    // From then on as often as before.
    later(6.0);
    settle(&mut runtime);
    assert_eq!(asks(&mut runtime), before + 1);
}

/// Whoever is asked to run something on another machine runs it here.
#[test]
fn over_ssh_the_row_has_one_line_for_this_computer() {
    let runtime = scene_timed("connect-switch-ssh", goes_on);
    assert!(shows(&runtime, "run this in a terminal on this computer:"));
    let line = format!("ssh -t workshop '{LINE}'");
    assert_eq!(text_of(&runtime, COMMAND), Some(line));
    // It is typed here, and talia is looked for there.
    assert!(shows(&runtime, "If talia is not there on Workshop, "));
}

/// The command signs in by itself: nobody is asked here to do it first, for nothing.
#[test]
fn the_command_is_there_without_a_sign_in() {
    let stage = Stage::new();
    let mut runtime = without(&stage, &unlinked());
    state_is(&mut runtime, &unlinked_for("never"));
    assert_eq!(switch(&runtime), None);
    assert_eq!(text_of(&runtime, COMMAND).as_deref(), Some(LINE));
    assert!(runtime.find("connect-sign-in").is_none());
}

#[test]
fn an_older_server_has_the_usual_command_and_what_to_do_without_it() {
    let stage = Stage::new();
    let mut older = unlinked();
    older["linkableHere"] = Value::from(false);
    let mut runtime = page(&stage, &unlinked());
    state_is(&mut runtime, &older);
    assert_eq!(switch(&runtime), None);
    assert_eq!(text_of(&runtime, COMMAND).as_deref(), Some(LINE));
    assert!(shows(&runtime, "If talia is not there on "));
    assert!(shows(&runtime, "Once talia is updated there"));
}
