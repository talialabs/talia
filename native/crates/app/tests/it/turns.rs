//! What is done with a turn: plan mode, compacting, the queue, going back, forks.

use serde_json::json;
use talia_native_client::{Action, Event, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, settle};

#[test]
fn a_long_plan_is_cut_until_it_is_expanded() {
    let mut runtime = scene("plan");
    assert!(runtime.find("plan-card").is_some());
    let height = |runtime: &rune::Runtime<talia_native::app::App>| {
        let elements = runtime.elements();
        { elements.iter() }
            .find(|element| element.key.as_deref() == Some("plan-card"))
            .map(|card| card.rect[3])
    };
    let cut = height(&runtime);
    runtime.click("plan-more");
    settle(&mut runtime);
    assert!(height(&runtime) > cut, "{cut:?}");
}

#[test]
fn a_plan_is_downloaded_beside_what_is_there() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("plan");
    // Without a folder for downloads there is nothing to press.
    runtime.click("plan-menu:proposed");
    settle(&mut runtime);
    assert!(runtime.find("plan-copy").is_some());
    assert!(runtime.find("plan-download").is_none());
    runtime.state.downloads = Some(folder.path().to_owned());
    for _ in 0..2 {
        runtime.update(|_, _| ());
        runtime.click("plan-download");
        settle(&mut runtime);
        runtime.click("plan-menu:proposed");
        settle(&mut runtime);
    }
    let read = |name: &str| std::fs::read_to_string(folder.path().join(name)).expect("the file");
    let first = read("start-the-fog-signal-at-once.md");
    assert!(first.starts_with("# Start the fog signal at once\n"));
    assert!(first.ends_with("no other module changes.\n"));
    assert_eq!(read("start-the-fog-signal-at-once (1).md"), first);
}

#[test]
fn a_plan_is_saved_to_the_workspace_once() {
    let mut runtime = scene("plan");
    runtime.click("plan-menu:proposed");
    settle(&mut runtime);
    runtime.click("plan-save-entry");
    settle(&mut runtime);
    runtime.click("plan-confirm");
    settle(&mut runtime);
    // Pressed again while the file is written.
    runtime.click("plan-confirm");
    settle(&mut runtime);
    let calls = |runtime: &rune::Runtime<talia_native::app::App>| {
        { actions(runtime).iter() }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.method == "projects.writeFile" => {
                    Some((*number, call.payload.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let asked = calls(&runtime);
    assert_eq!(asked.len(), 1, "{asked:?}");
    let (number, payload) = &asked[0];
    assert_eq!(payload["cwd"], "/work/lighthouse");
    assert_eq!(payload["relativePath"], "start-the-fog-signal-at-once.md");
    let number = *number;
    let refusal = Refusal {
        tag: String::new(),
        text: "No such folder.".into(),
    };
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    });
    settle(&mut runtime);
    let error = |runtime: &rune::Runtime<talia_native::app::App>| {
        let save = main_of(runtime).turns.plan_save.as_ref();
        save.and_then(|save| save.error.clone())
    };
    assert_eq!(
        error(&runtime).as_deref(),
        Some("Could not save plan. No such folder.")
    );
    runtime.click("plan-confirm");
    settle(&mut runtime);
    let (number, _) = calls(&runtime)[1].clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Ok(json!({"relativePath": "start-the-fog-signal-at-once.md"}));
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).turns.plan_save.is_none());
    let said = main_of(&runtime)
        .rows
        .iter()
        .find_map(|row| row.aside.said.clone());
    assert_eq!(
        said,
        Some((
            "Plan saved to workspace: start-the-fog-signal-at-once.md".to_owned(),
            false
        ))
    );
}
