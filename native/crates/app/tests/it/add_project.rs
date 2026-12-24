//! "Add project" with more than one machine known.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::app::places::Step;

use crate::{scene, settle};

/// What the open step says about its machine.
fn machine(runtime: &Runtime<App>) -> Option<String> {
    let mut elements = runtime.elements().into_iter();
    let row = elements.find(|one| one.key.as_deref() == Some("add-machine"))?;
    row.label
}

/// Goes through every step, and gives what each says about its machine.
fn steps(name: &str) -> Vec<Option<String>> {
    let mut runtime = scene(name);
    let mut said = Vec::new();
    let steps = [
        None,
        Some(Step::Folder),
        Some(Step::Address),
        Some(Step::Destination(
            "https://example.com/acme/lamp".to_owned(),
        )),
    ];
    for step in steps {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_config(&json!({"newProjectsRoot": "/home/keeper/new", "settings": {}}));
            main.open_add_project();
            if let Some(step) = step {
                main.choose_source(step);
            }
        });
        settle(&mut runtime);
        assert!(runtime.find("add-dialog").is_some());
        said.push(machine(&runtime));
    }
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_new_project();
    });
    settle(&mut runtime);
    assert!(runtime.find("making-dialog").is_some());
    said.push(machine(&runtime));
    let github = &talia_native_client::starts::projects::HOSTS[0];
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_lookup(github);
    });
    settle(&mut runtime);
    said.push(machine(&runtime));
    said
}

#[test]
fn every_step_names_its_machine_once_there_is_a_second_one() {
    let desk = Some("On Desk".to_owned());
    assert_eq!(steps("spread"), vec![desk; 6]);
}

#[test]
fn with_one_machine_no_step_names_it() {
    assert_eq!(steps("field"), vec![None; 6]);
}
