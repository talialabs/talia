//! A field that a press opens has the keyboard: what is typed goes into it, and a space presses
//! nothing beside it.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::{App, Screen};
use talia_native::pull_review_scenes::{edit_detail, talk_activity};
use talia_native::{issues_scenes, pdf_scenes, scenes};

use crate::window::actions;
use crate::{scene_timed, settle};

fn shown(name: &str) -> Runtime<App> {
    scene_timed(name, || scenes::NOW)
}

/// Brings `key` into the window and presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    runtime.click(key);
    settle(runtime);
}

/// "a b", one key at a time: whether the field took it, with no call sent by it.
fn takes(runtime: &mut Runtime<App>, field: &str) -> Result<(), String> {
    let calls = actions(runtime).len();
    for letter in ["a", " ", "b"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
        settle(runtime);
    }
    let sent = actions(runtime).len() - calls;
    let all = runtime.elements();
    let Some(held) = all.iter().find(|one| one.key.as_deref() == Some(field)) else {
        return Err("the field is gone".to_owned());
    };
    // The keyboard is on the field or on what it is made of, and so are its words.
    let mut inside = { all.iter() }.filter(|one| one.path.starts_with(&held.path));
    let Some(has) = inside.find(|one| one.focused) else {
        let elsewhere = all.iter().find(|one| one.focused);
        return Err(format!(
            "no focus, it is on {:?}",
            elsewhere.map(|one| (&one.key, &one.role))
        ));
    };
    let held_words = { all.iter() }
        .filter(|one| one.path.starts_with(&held.path))
        .any(|one| one.text.as_deref().is_some_and(|text| text.contains("a b")));
    // A token and a key are not shown, so their words are not to be had.
    let hidden = ["token", "voice-key-field", "generator-key", "pdf-password"].contains(&field);
    if !held_words && !hidden {
        return Err(format!("holds {:?}", has.text));
    }
    if sent > 0 {
        return Err(format!("{sent} calls"));
    }
    Ok(())
}

/// The page of a pull request with what was said, one comment of it this person's.
fn talk() -> Runtime<App> {
    let mut runtime = shown("pull-talk");
    let mut activity = talk_activity();
    activity["comments"][0]["canEdit"] = true.into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    for (method, answer) in [
        ("pullRequests.invalidate", serde_json::Value::Null),
        ("pullRequests.detail", edit_detail()),
        ("pullRequests.activity", activity),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    settle(&mut runtime);
    runtime
}

/// A file view whose PDF wants its password.
fn locked_pdf() -> Runtime<App> {
    let mut runtime = shown("pdf");
    runtime.update(|app, _| pdf_scenes::locked(app));
    settle(&mut runtime);
    runtime
}

/// Where, how to get there, the presses that open it, the field.
type Place = (
    &'static str,
    fn() -> Runtime<App>,
    &'static [&'static str],
    &'static str,
);

#[test]
fn every_field_a_press_opens_takes_what_is_typed() {
    let places: [Place; 17] = [
        ("pull title", talk, &["pull-title-edit"], "pull-title-field"),
        (
            "pull description",
            talk,
            &["pull-body-edit"],
            "pull-body-field",
        ),
        ("pull reply", talk, &["pull-reply:t1"], "pull-reply"),
        ("pull comment", talk, &["pull-edit:c1"], "pull-comment-edit"),
        ("pull labels", talk, &["pull-labels"], "pick-search"),
        (
            "issue title",
            || shown("issue"),
            &["issue-edit-title"],
            "issue-title-field",
        ),
        (
            "issue text",
            || shown("issue"),
            &["issue-edit-body"],
            "issue-body-field",
        ),
        (
            "new task",
            || shown("scheduled"),
            &["new-task"],
            "task-form-title",
        ),
        (
            "new secret",
            || shown("settings-secrets"),
            &["secret-add"],
            "secret-name",
        ),
        (
            "own model",
            || shown("providers-models"),
            &["models-add"],
            "models-new",
        ),
        (
            "tracker token",
            || shown("source-control-token"),
            &[],
            "token",
        ),
        (
            "model editor",
            || shown("providers-models"),
            &["model-edit-claude-lantern-preview"],
            "model-edit-name",
        ),
        ("voice key", || shown("voice-key"), &[], "voice-key-field"),
        (
            "new text generator",
            || shown("generators"),
            &["generators-add"],
            "generator-key",
        ),
        (
            "new price",
            || shown("usage-prices"),
            &["prices-add"],
            "price-new:2-Model",
        ),
        (
            "PDF password, after Unlock",
            locked_pdf,
            &["pdf-unlock"],
            "pdf-password",
        ),
        (
            "line comment",
            || shown("pull-lines"),
            &[],
            "pull-line-comment",
        ),
    ];
    let mut wrong = Vec::new();
    for (place, open, presses, field) in places {
        let mut runtime = open();
        for press in presses {
            reach(&mut runtime, press);
        }
        match takes(&mut runtime, field) {
            Ok(()) => eprintln!("right: {place}"),
            Err(why) => wrong.push(format!("{place}: {why}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// "Add environment" (B3-15). A field that a link filled does not take it: a Return on its way
/// would connect.
#[test]
fn the_pairing_link_field_has_the_keyboard_when_a_press_opens_it() {
    let mut runtime = shown("environments");
    crate::machines::environments(&mut runtime);
    reach(&mut runtime, "add-another");
    for letter in ["a", " ", "b"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
        settle(&mut runtime);
    }
    let Screen::Pairing(pairing) = &runtime.state.screen else {
        panic!("not the pairing screen");
    };
    assert_eq!(pairing.link.text, "a b");

    let mut runtime = shown("environments");
    runtime.update(|app, _| {
        app.add_machine();
        let Screen::Pairing(form) = &mut app.screen else {
            panic!("not the pairing screen");
        };
        form.filled = Some(("a link".to_owned(), scenes::NOW));
    });
    settle(&mut runtime);
    let focused = runtime.elements().into_iter().find(|one| one.focused);
    assert!(focused.is_none(), "{:?}", focused.map(|one| one.key));
}

/// The list of a service's models comes after its view opened; the search comes with it.
#[test]
fn a_model_search_takes_the_keyboard_when_the_list_comes() {
    let mut runtime = shown("generators");
    reach(&mut runtime, "generator-more-openai");
    reach(&mut runtime, "generator-models");
    assert!(runtime.find("generator-models-filter").is_none());
    let models: Vec<_> = { 0..12 }
        .map(|one| serde_json::json!({ "id": format!("m{one}"), "name": format!("Model {one}") }))
        .collect();
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(
        main,
        "server.listTextGeneratorModels",
        Ok(serde_json::json!({ "models": models })),
    );
    settle(&mut runtime);
    takes(&mut runtime, "generator-models-filter").expect("the search");
}

/// Only an age the user just asked for takes it, as in the web app: not one that was saved.
#[test]
fn custom_storage_days_take_the_keyboard_when_custom_is_picked() {
    let mut runtime = shown("settings-maintenance");
    let held = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements();
        let field = { all.iter() }.find(|one| one.key.as_deref() == Some(key));
        let path = field.expect("a field of days").path.clone();
        let mut inside = { all.iter() }.filter(|one| one.path.starts_with(&path));
        inside.any(|one| one.focused)
    };
    assert!(!held(&runtime, "days-inactive"), "a saved age took it");
    reach(&mut runtime, "age-logs-trigger");
    for key in [Key::End, Key::Enter] {
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
    }
    for digit in ["4", "5"] {
        runtime.key(KeyEvent::from(Key::Text(digit.to_owned())));
        settle(&mut runtime);
    }
    assert!(held(&runtime, "days-logs"), "the keyboard is elsewhere");
    let calls = actions(&runtime).len();
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let sent = format!("{:?}", &actions(&runtime)[calls..]);
    assert!(sent.contains("45"), "{sent}");
}
