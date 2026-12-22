//! Every control of every screen is pressed, and each must change something or be marked
//! disabled. The screens are those of the made-up data, with what a press opens followed one step
//! further (menus, popovers, the rows of a fold).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rune::{ElementInfo, Runtime};
use talia_native::app::{App, Server};
use talia_native::scenes;

use crate::{scene, settle};

const CONTROLS: [&str; 8] = [
    "button",
    "tab",
    "menuitem",
    "menuitemradio",
    "menuitemcheckbox",
    "option",
    "checkbox",
    "radio",
];

fn controls(runtime: &Runtime<App>) -> Vec<ElementInfo> {
    { runtime.elements().into_iter() }
        .filter(|element| {
            CONTROLS.contains(&element.role)
                && !element.exiting
                && !element.inert
                && element.rect[2] > 0.0
                && element.rect[3] > 0.0
        })
        .collect()
}

fn name(element: &ElementInfo) -> String {
    let name = element.accessible_name.clone().unwrap_or_default();
    format!("{} {name:?}", element.role)
}

/// Where it is and what it is, which a fresh start of the same screen repeats.
fn place(element: &ElementInfo) -> (String, String) {
    (element.path.clone(), name(element))
}

/// All that a press can change: what is on the screen and what was asked of the server.
fn seen(runtime: &Runtime<App>) -> String {
    let mut seen = String::new();
    for element in runtime.elements() {
        if element.exiting || element.role == "tooltip" {
            continue;
        }
        let [x, y, w, h] = element.rect.map(f32::round);
        writeln!(
            seen,
            "{} {:?} {:?} {} {x} {y} {w} {h} {}",
            element.role,
            element.accessible_name,
            element.text,
            element.disabled,
            element.opacity
        )
        .expect("a string takes it");
    }
    // What is chosen, checked or open, which the list above does not say.
    for (_, node) in runtime.accessibility_tree().nodes {
        writeln!(
            seen,
            "{:?} {:?} {:?}",
            node.is_selected(),
            node.toggled(),
            node.is_expanded()
        )
        .expect("a string takes it");
    }
    if let Some(main) = runtime.state.main()
        && let Server::Scripted(actions) = &main.server
    {
        writeln!(seen, "asked {}", actions.len()).expect("a string takes it");
    }
    seen
}

fn focused(runtime: &Runtime<App>) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|element| element.focused)
        .map(|element| element.path)
}

/// Presses it and says whether anything came of it; none when a pointer cannot reach it, as with a
/// row that is scrolled away.
fn press(runtime: &mut Runtime<App>, element: &ElementInfo) -> Option<bool> {
    drop(runtime.take_copy_request());
    drop(runtime.take_url_requests());
    let before = seen(runtime);
    let focus = focused(runtime);
    runtime.try_click(&element.path).ok()?;
    settle(runtime);
    let asked = runtime.take_copy_request().is_some()
        || !runtime.take_url_requests().is_empty()
        || !runtime.take_path_requests().is_empty()
        || runtime.file_dialog().is_some();
    // The press itself gives the control the keyboard: that is not its doing.
    let moved = focused(runtime).filter(|now| *now != element.path && Some(now) != focus.as_ref());
    Some(asked || moved.is_some() || seen(runtime) != before)
}

/// What the screen's controls do: the dead ones, and the ones shown as not to be pressed.
fn walk(screen: &str, dead: &mut BTreeSet<String>, off: &mut BTreeSet<String>) -> usize {
    let first = controls(&scene(screen));
    let known: BTreeSet<_> = first.iter().map(place).collect();
    let mut pressed = 0;
    let mut tried = BTreeSet::new();
    for control in &first {
        if control.disabled {
            off.insert(name(control));
            continue;
        }
        let mut runtime = scene(screen);
        let Some(here) = controls(&runtime)
            .into_iter()
            .find(|found| place(found) == place(control))
        else {
            continue;
        };
        match press(&mut runtime, &here) {
            Some(true) => pressed += 1,
            Some(false) => {
                pressed += 1;
                dead.insert(name(control));
                continue;
            }
            None => continue,
        }
        // What the press brought up.
        for next in controls(&runtime) {
            if known.contains(&place(&next)) || !tried.insert(name(&next)) {
                continue;
            }
            if next.disabled {
                off.insert(name(&next));
                continue;
            }
            let mut again = scene(screen);
            if again.try_click(&control.path).is_err() {
                continue;
            }
            settle(&mut again);
            let Some(next) = controls(&again)
                .into_iter()
                .find(|found| place(found) == place(&next))
            else {
                continue;
            };
            if let Some(did) = press(&mut again, &next) {
                pressed += 1;
                if !did {
                    dead.insert(format!("{} after {}", name(&next), name(control)));
                }
            }
        }
    }
    pressed
}

/// Controls that are right to do nothing here, each with why.
const EXPECTED: [(&str, &str); 0] = [];

#[test]
fn every_control_does_something_or_says_that_it_cannot() {
    let mut dead: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let mut off = BTreeSet::new();
    let mut pressed = 0;
    for (screen, _) in scenes::ALL {
        // The dark ones have the same controls, and the longest thread only takes long.
        if screen.ends_with("dark") || *screen == "very-long" {
            continue;
        }
        let mut here = BTreeSet::new();
        pressed += walk(screen, &mut here, &mut off);
        for control in here {
            dead.entry(control).or_default().push(screen);
        }
    }
    dead.retain(|control, _| !EXPECTED.iter().any(|(expected, _)| expected == control));
    println!("{pressed} presses; shown as disabled: {off:#?}");
    assert!(dead.is_empty(), "{pressed} presses, dead: {dead:#?}");
}
