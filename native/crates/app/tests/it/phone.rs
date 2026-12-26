//! "Phone & browser" in the settings: the way to the page of the account, and what is said of this
//! computer.

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::connect_switch_scenes::{asked, linked, says};

use crate::window::main_of;
use crate::{scene, settle};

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
            "Your phone cannot reach this computer yet. Share it, so that it can.",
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
            "Your phone cannot reach this computer yet. Sign in here first, then share it.",
            false,
            true,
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

/// What was heard on another page may be long ago.
#[test]
fn the_machine_is_asked_when_the_page_opens() {
    let mut runtime = scene("connect-switch-off");
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    let before = asked(main_of(&runtime)).len();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Phone);
    settle(&mut runtime);
    assert!(says_of_it(&runtime).starts_with("Checking"));
    assert!(asked(main_of(&runtime)).len() > before);
    let main = runtime.state.main_mut().expect("the main screen");
    says(main, &linked());
    settle(&mut runtime);
    assert!(says_of_it(&runtime).starts_with("Your phone can reach"));
}
