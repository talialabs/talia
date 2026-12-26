//! "Use another account": the browser is signed in there still when the app is not.

use super::*;

const NO_OTHER: &str = "You are signed out of Talia Connect. No other account was signed in.";

fn shows(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| runtime.find(key).is_some());
}

/// The account's page, with the button that is asked for.
fn opens(runtime: &mut Runtime<App>, key: &str) {
    let main = runtime.state.main_mut().expect("a screen");
    main.open_settings(Page::Connect);
    shows(runtime, key);
}

/// Not what a press has taken away, which fades for a moment.
fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| !one.exiting && one.text.as_deref() == Some(words))
}

fn user(runtime: &Runtime<App>) -> Option<String> {
    runtime.state.connect_who()?.user
}

fn is_choice(page: &str) -> bool {
    page.ends_with("&client=app&choose=1")
}

#[test]
fn another_account_takes_the_place_of_the_one_that_is_signed_in() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the machine", |_| saved(&stage).len() == 2);
    opens(&mut runtime, "connect-another");
    runtime.click("connect-another");
    // Nothing would be lost, so nothing is asked.
    let page = the_page(&mut runtime);
    assert!(is_choice(&page), "{page}");
    assert_eq!(user(&runtime), None, "signed out first");
    until(&mut runtime, "its machine to leave", |_| {
        saved(&stage).len() == 1
    });

    "user_2".clone_into(&mut stage.there.user.lock().expect("the user"));
    stage.say_yes_on(&page);
    until(&mut runtime, "the other one", |runtime| {
        user(runtime).as_deref() == Some("user_2")
    });
    assert!(!says(&runtime, NO_OTHER));
}

#[test]
fn whoever_gives_up_the_other_account_is_told_that_nobody_is_signed_in() {
    let stage = Stage::new();
    paired(&stage, "workshop");
    let mut runtime = signed_in(&stage);
    opens(&mut runtime, "connect-another");
    runtime.click("connect-another");
    the_page(&mut runtime);
    shows(&mut runtime, "connect-here-cancel");
    runtime.click("connect-here-cancel");
    shows(&mut runtime, "connect-here-no-other");
    assert!(says(&runtime, NO_OTHER));
    assert_eq!(user(&runtime), None);

    // Once more, from there.
    runtime.click("connect-another-here");
    // From the press on, in every frame: nobody is told of an end before there is one.
    until(&mut runtime, "the way to the browser", |runtime| {
        assert!(!says(runtime, NO_OTHER), "it is under way");
        runtime.find("connect-here-copy").is_some()
    });
    let page = the_page(&mut runtime);
    assert!(is_choice(&page), "{page}");
    until(&mut runtime, "the end of the words", |runtime| {
        let mut all = runtime.elements().into_iter();
        all.all(|one| one.text.as_deref() != Some(NO_OTHER))
    });
    shows(&mut runtime, "connect-here-cancel");
    runtime.click("connect-here-cancel");
    shows(&mut runtime, "connect-here-no-other");

    // It is not there for good.
    let main = runtime.state.main_mut().expect("the workshop's");
    main.open_settings(Page::Environments);
    // It draws: nothing else tells the window of a page that no press has opened.
    crate::settle(&mut runtime);
    opens(&mut runtime, "connect-another-here");
    assert!(!says(&runtime, NO_OTHER));

    // "Sign in" is what it was, also after the other.
    runtime.click("connect-sign-in-here");
    let page = the_page(&mut runtime);
    assert!(!page.contains("choose"), "{page}");
    shows(&mut runtime, "connect-here-cancel");
    runtime.click("connect-here-cancel");
    shows(&mut runtime, "connect-sign-in-here");
    assert!(!says(&runtime, NO_OTHER));
}

/// The one question is that of the sign-out, and what the person agreed to lose does not stay.
#[test]
fn another_account_asks_once_when_something_would_be_lost() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    write_on_an_issue(&mut runtime, "Half a comment");
    opens(&mut runtime, "connect-another");
    runtime.click("connect-another");
    crate::double_press::wait(&mut runtime, 0.6);
    assert!(says(&runtime, "Sign out to use another account?"));
    runtime.click("connect-sign-out-cancel");
    some_frames(&mut runtime);
    assert_eq!(user(&runtime).as_deref(), Some("user_1"));
    assert_eq!(runtime.take_url_requests(), Vec::<String>::new());

    runtime.click("connect-another");
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-sign-out-confirm");
    let page = the_page(&mut runtime);
    assert!(is_choice(&page), "{page}");
    until(&mut runtime, "the end of its screen", |runtime| {
        runtime.state.main().is_none()
    });
    assert_eq!(saved(&stage), []);

    "user_2".clone_into(&mut stage.there.user.lock().expect("the user"));
    stage.say_yes_on(&page);
    until(&mut runtime, "the other one", |runtime| {
        user(runtime).as_deref() == Some("user_2")
    });
}

#[test]
fn a_plain_sign_out_after_a_no_opens_no_page() {
    let stage = Stage::new();
    let mut runtime = at_the_machine(&stage);
    write_on_an_issue(&mut runtime, "Half a comment");
    opens(&mut runtime, "connect-another");
    runtime.click("connect-another");
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-sign-out-cancel");
    runtime.frame(FRAME);
    runtime.click("connect-sign-out");
    crate::double_press::wait(&mut runtime, 0.6);
    assert!(says(&runtime, "Sign out of Talia Connect?"));
    runtime.click("connect-sign-out-confirm");
    until(&mut runtime, "the end", |runtime| user(runtime).is_none());
    some_frames(&mut runtime);
    assert_eq!(runtime.take_url_requests(), Vec::<String>::new());
    assert!(!says(&runtime, NO_OTHER));
}

/// The first screen and the environments offer the sign-in alone, until somebody has wanted another
/// account.
#[test]
fn another_account_is_offered_on_the_page_of_the_account() {
    for (scene, there) in [
        ("connect-first", false),
        ("connect-signed-out", false),
        ("connect-account-out", true),
        ("connect-no-other", true),
    ] {
        let runtime = crate::scene_in(scene, SIZE, || scenes::NOW);
        assert!(runtime.find("connect-sign-in-here").is_some(), "{scene}");
        let found = runtime.find("connect-another-here").is_some();
        assert_eq!(found, there, "{scene}");
        assert_eq!(says(&runtime, NO_OTHER), scene == "connect-no-other");
    }
}
