//! The windows with several steps: in each they are the same part, say which of how many they are
//! and have room in a narrow window, and one goes by them only where one may.

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::app::access::Step;
use talia_native::{SIZE, scenes};

use crate::window::main_of;
use crate::{scene, scene_in, settle};

/// A scene, what holds the steps in it, the keys of them, and what each is called.
type Window = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

const PROVIDER: &[&str] = &["add-step-0", "add-step-1", "add-step-2"];
const GENERATOR: &[&str] = &["generator-step-0", "generator-step-1"];
const MCP: &[&str] = &["mcp-step-0", "mcp-step-1", "mcp-step-2"];
const SETUP: &[&str] = &["setup-step-publish", "setup-step-devices"];

const WINDOWS: &[Window] = &[
    (
        "providers-add",
        "add-provider-dialog",
        PROVIDER,
        &["Provider", "Identity"],
    ),
    (
        "providers-add-config",
        "add-provider-dialog",
        PROVIDER,
        &["Provider", "Identity"],
    ),
    (
        "generators-add",
        "generator-dialog",
        GENERATOR,
        &["Connect", "Use it"],
    ),
    (
        "generators-use",
        "generator-dialog",
        GENERATOR,
        &["Connect", "Use it"],
    ),
    (
        "access-mcp-level",
        "mcp-body",
        MCP,
        &["App", "Access", "Connect"],
    ),
    (
        "connect-setup",
        "connect-setup-card",
        SETUP,
        &["Publish", "Connect devices"],
    ),
];

fn found(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

#[test]
fn every_window_with_steps_says_which_of_how_many_each_is() {
    for (scene_name, _, keys, names) in WINDOWS {
        let runtime = scene(scene_name);
        for (at, name) in names.iter().enumerate() {
            let said = found(&runtime, keys[at]).accessible_name;
            let said = said.expect("a name");
            let should = format!("{name}, step {} of {}", at + 1, keys.len());
            assert!(said.starts_with(&should), "{scene_name}: {said}");
        }
    }
}

#[test]
fn the_steps_stay_in_their_window_at_every_width_and_no_name_is_cut() {
    for (scene_name, outer, keys, _) in WINDOWS {
        for wide in [SIZE.0, 400.0] {
            let runtime = scene_in(scene_name, (wide, SIZE.1), || scenes::NOW);
            let [left, _, room, _] = found(&runtime, outer).rect;
            for key in *keys {
                let one = found(&runtime, key);
                let [x, _, width, _] = one.rect;
                let what = format!("{scene_name}, {wide}: {key} {:?}", one.rect);
                assert!(x >= left - 0.5 && x + width <= left + room + 0.5, "{what}");
                let inside = format!("{}/", one.path);
                let all = runtime.elements().into_iter();
                let mut words = all.filter(|one| one.path.starts_with(&inside));
                assert!(words.all(|one| !one.text_cut), "{what} is cut");
            }
        }
    }
}

#[test]
fn one_goes_back_by_the_steps_of_an_apps_access_and_not_forward() {
    let mut runtime = scene("access-mcp");
    let step = |runtime: &Runtime<App>| main_of(runtime).mcp_wizard().expect("it is open").step;
    assert!(found(&runtime, "mcp-step-2").disabled);
    press(&mut runtime, "mcp-step-2");
    assert_eq!(step(&runtime), Step::App);

    press(&mut runtime, "app-claude");
    press(&mut runtime, "mcp-next");
    press(&mut runtime, "mcp-next");
    assert_eq!(step(&runtime), Step::Connect);
    press(&mut runtime, "mcp-step-1");
    assert_eq!(step(&runtime), Step::Access);
    press(&mut runtime, "mcp-step-2");
    assert_eq!(step(&runtime), Step::Access);

    // By the keyboard too, which stays on the step.
    runtime.update(|_, tx| tx.focus("mcp-step-0", true));
    settle(&mut runtime);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert_eq!(step(&runtime), Step::App);
    assert!(found(&runtime, "mcp-step-0").focused);
}

#[test]
fn one_goes_back_by_the_first_step_of_a_text_generator() {
    let mut runtime = scene("generators-use");
    press(&mut runtime, "generator-step-0");
    assert!(found(&runtime, "generator-step-1").disabled);
    assert!(!found(&runtime, "generator-step-0").disabled);
    assert!(runtime.find("generator-connect").is_some());
}
