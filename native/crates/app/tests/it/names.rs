//! What a screen reader is given on every screen there is a scene of: nothing that can be pressed
//! or typed into goes without a name or a role, every dialog is named and holds the keyboard.

use std::collections::BTreeMap;

use rune::{ElementInfo, Key, KeyEvent};
use talia_native::scenes;

use crate::{scene, settle, still};

const CONTROLS: &[&str] = &[
    "button",
    "checkbox",
    "combobox",
    "link",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "searchbox",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "textbox",
    "treeitem",
];

fn named(element: &ElementInfo) -> bool {
    let name = element.accessible_name.as_deref();
    name.is_some_and(|name| !name.trim().is_empty())
}

fn dialog(element: &ElementInfo) -> bool {
    matches!(element.role, "dialog" | "alertdialog")
}

/// The path without the scene's own numbers, so that one fault is said once.
fn found(faults: &mut BTreeMap<String, String>, what: &str, scene: &str, element: &ElementInfo) {
    let key = format!("{what}: {} {}", element.role, element.path);
    faults.entry(key).or_insert_with(|| scene.to_owned());
}

#[test]
fn every_control_and_dialog_of_every_scene_has_a_name() {
    let mut faults = BTreeMap::new();
    for (name, _) in scenes::ALL {
        still::forget();
        let runtime = scene(name);
        for element in runtime.elements() {
            if element.exiting || element.inert {
                continue;
            }
            let control = CONTROLS.contains(&element.role);
            if (element.focusable || control || dialog(&element)) && !named(&element) {
                found(&mut faults, "no name", name, &element);
            }
            if element.focusable && element.role.is_empty() {
                found(&mut faults, "no role", name, &element);
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

#[test]
fn a_dialog_does_not_let_the_keyboard_out() {
    let mut faults = BTreeMap::new();
    for (name, _) in scenes::ALL {
        still::forget();
        let mut runtime = scene(name);
        let dialogs = |elements: &[ElementInfo]| {
            { elements.iter() }
                .filter(|element| dialog(element) && !element.exiting && !element.inert)
                .map(|element| element.path.clone())
                .collect::<Vec<_>>()
        };
        if dialogs(&runtime.elements()).is_empty() {
            continue;
        }
        // Once the keyboard is in a dialog, going on and back stays in one.
        for press in 0..40 {
            let mut key = KeyEvent::from(Key::Tab);
            key.mods.shift = press >= 20;
            runtime.key(key);
            settle(&mut runtime);
            let elements = runtime.elements();
            let open = dialogs(&elements);
            let Some(on) = elements.iter().find(|element| element.focused) else {
                continue;
            };
            let inside = |path: &String| {
                on.path
                    .strip_prefix(path.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            };
            if !open.is_empty() && !open.iter().any(inside) {
                found(&mut faults, "outside its dialog", name, on);
                break;
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}
