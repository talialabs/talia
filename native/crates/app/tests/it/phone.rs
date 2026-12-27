//! "Phone & browser" in the settings: the way to the page of the account, and what is said of this
//! computer.

use rune::Runtime;
use serde_json::json;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native::connect_switch_scenes::{asked, linked, may_everything, says, unlinked};
use talia_native_client::access::Ask;
use talia_native_client::{Action, Event, Machine, NOT_CONNECTED, NOT_REACHED, Refusal};

use crate::window::main_of;
use crate::{goes_on, later, scene, scene_timed, settle};

fn says_of_it(runtime: &Runtime<App>) -> String {
    let all = runtime.elements().into_iter();
    let mut said = all.filter(|one| one.key.as_deref() == Some("phone-reach"));
    said.next().and_then(|one| one.text).unwrap_or_default()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.any(|text| text.contains(words))
}

#[test]
fn it_says_whether_a_phone_reaches_this_computer_and_what_is_left_to_do() {
    for (name, words, leads, signs_in) in [
        (
            "phone-reached",
            "Your phone can reach this computer. Sign in there with the same account.",
            false,
            false,
        ),
        (
            "phone-off",
            "Your phone cannot reach this computer yet. Switch on Talia Connect for it, \
             then it can.",
            true,
            false,
        ),
        (
            "phone-shut",
            "Talia Connect is on, but your phone cannot reach this computer.",
            true,
            false,
        ),
        (
            "phone-signed-out",
            "Your phone cannot reach this computer yet. Sign in here first, then switch on \
             Talia Connect for it.",
            false,
            true,
        ),
        (
            "phone-unchecked",
            "Talia Connect is on for this computer. Whether your phone can reach it has not been \
             checked yet.",
            false,
            false,
        ),
        (
            "phone-asking",
            "Checking whether your phone can reach this computer…",
            false,
            false,
        ),
    ] {
        let mut runtime = scene(name);
        settle(&mut runtime);
        assert_eq!(says_of_it(&runtime), words, "{name}");
        assert_eq!(runtime.find("phone-settings").is_some(), leads, "{name}");
        assert_eq!(runtime.find("phone-sign-in").is_some(), signs_in, "{name}");
        // The tick is a promise: only where it was looked at.
        let ticked = runtime.find("phone-tick").is_some();
        assert_eq!(ticked, name == "phone-reached", "{name}");
        // The way there is the same for everybody.
        assert!(runtime.find("qr").is_some(), "{name}");
        assert!(shows(&runtime, "open app.talialabs.dev in any browser"));
        assert!(shows(&runtime, "Add to Home Screen"));
    }
    let shut = scene("phone-shut");
    assert!(shows(&shut, "port 7844 is blocked"));
}

#[test]
fn what_is_left_to_do_is_a_press_away() {
    let mut runtime = scene("phone-off");
    settle(&mut runtime);
    runtime.click("phone-settings");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Access));
}

/// The questions what this session may do, by their numbers.
fn session_asked(runtime: &Runtime<App>) -> Vec<u64> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scene has no server");
    };
    let asked = actions.iter().filter_map(|action| match action {
        Action::Access {
            number,
            ask: Ask::Session,
        } => Some(*number),
        _ => None,
    });
    asked.collect()
}

/// The page, come to from "Sharing & access" by way of another one. What the session may do is
/// forgotten there.
fn opened() -> Runtime<App> {
    let mut runtime = scene_timed("connect-switch-off", goes_on);
    let main = runtime.state.main_mut().expect("the main screen");
    says(main, &unlinked());
    main.open_settings(Page::General);
    settle(&mut runtime);
    let (rights, states) = (
        session_asked(&runtime).len(),
        asked(main_of(&runtime)).len(),
    );
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Phone);
    settle(&mut runtime);
    assert!(says_of_it(&runtime).starts_with("Checking"));
    // First what it may ask, then how the machine stands.
    assert_eq!(session_asked(&runtime).len(), rights + 1);
    assert_eq!(asked(main_of(&runtime)).len(), states);
    runtime
}

fn hears(runtime: &mut Runtime<App>, hear: impl FnOnce(&mut Main)) {
    hear(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

/// What was heard on another page may be long ago.
#[test]
fn the_machine_is_asked_when_the_page_opens() {
    let mut runtime = opened();
    let before = asked(main_of(&runtime)).len();
    hears(&mut runtime, |main| {
        may_everything(main, "remote-reachable")
    });
    assert!(says_of_it(&runtime).starts_with("Checking"));
    assert_eq!(asked(main_of(&runtime)).len(), before + 1);
    hears(&mut runtime, |main| says(main, &linked()));
    assert!(says_of_it(&runtime).starts_with("Your phone can reach"));
}

/// Else "Checking" would stand there for ever.
#[test]
fn a_refused_question_is_said_and_asked_again() {
    let mut runtime = opened();
    let asks = session_asked(&runtime);
    let number = *asks.last().expect("a question");
    let refusal = Refusal {
        tag: NOT_REACHED.into(),
        text: NOT_CONNECTED.into(),
    };
    let answer = Err(refusal);
    hears(&mut runtime, |main| {
        main.heard(Event::Access { number, answer });
    });
    assert!(says_of_it(&runtime).starts_with("The app cannot tell now"));
    assert_eq!(session_asked(&runtime).len(), asks.len(), "not at once");
    later(6.0);
    settle(&mut runtime);
    assert_eq!(session_asked(&runtime).len(), asks.len() + 1);
    hears(&mut runtime, |main| {
        may_everything(main, "remote-reachable")
    });
    hears(&mut runtime, |main| says(main, &linked()));
    assert!(says_of_it(&runtime).starts_with("Your phone can reach"));
}

/// The app has no connection to the server here: how the shown machine stands is not said of it.
#[test]
fn another_machine_is_not_taken_for_this_computer() {
    let mut runtime = scene("phone-reached");
    runtime.update(|app, _| {
        app.machines.known = vec![Machine {
            environment_id: "env-without-a-screen".to_owned(),
            label: "Box".to_owned(),
            origin: "http://127.0.0.1:4773".to_owned(),
            current: false,
        }];
    });
    settle(&mut runtime);
    assert_eq!(
        says_of_it(&runtime),
        "The app cannot tell now whether your phone can reach this computer."
    );
    assert!(runtime.find("phone-tick").is_none());
    // It leads nowhere without a screen.
    assert!(runtime.find("phone-settings").is_none());
}

/// As on the page of the account: broadcast mode paints over who is signed in.
#[test]
fn the_account_is_painted_over_in_broadcast_mode() {
    for (name, place) in [
        ("phone-reached", "phone-account"),
        ("connect-account", "connect-account"),
    ] {
        let mut runtime = scene(name);
        let painted = |runtime: &Runtime<App>| {
            let mut all = runtime.elements().into_iter();
            all.any(|one| {
                one.key.as_deref() == Some("masked")
                    && one.path.contains(place)
                    && one.label.is_some_and(|words| words.contains('@'))
            })
        };
        settle(&mut runtime);
        assert!(!painted(&runtime), "{name}");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference("broadcastMode", json!(true));
        });
        settle(&mut runtime);
        assert!(painted(&runtime), "{name}");
    }
}
