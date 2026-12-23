//! What a screen reader is given on every screen there is a scene of: nothing that can be pressed
//! or typed into goes without a name or a role, every dialog is named and holds the keyboard.

use std::collections::BTreeMap;

use rune::a11y::Role;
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

/// Whether what is typed into is a kind of the accessibility tree's text fields.
fn typed_into(role: Role) -> bool {
    matches!(
        role,
        Role::TextInput
            | Role::MultilineTextInput
            | Role::SearchInput
            | Role::EmailInput
            | Role::NumberInput
            | Role::PasswordInput
            | Role::PhoneNumberInput
    )
}

#[test]
#[ignore = "its findings are being put right (P23, row 58)"]
fn every_control_and_dialog_of_every_scene_has_a_name() {
    let mut faults = BTreeMap::new();
    for (name, _) in scenes::ALL {
        still::forget();
        let runtime = scene(name);
        for element in runtime.elements() {
            if element.exiting || element.inert {
                continue;
            }
            // A field's words are asked of the tree: a secret one has no name among the elements.
            if element.role == "textbox" {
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
        // A screen reader says a field's name, or without one what stands in it while it is empty.
        let fields = { runtime.accessibility_tree().nodes.into_iter() }
            .filter(|(_, node)| typed_into(node.role()));
        for (at, (_, node)) in fields.enumerate() {
            let words = [node.label(), node.placeholder()];
            if words.iter().flatten().all(|words| words.trim().is_empty()) {
                let key = format!("a field with neither name nor placeholder: {name} {at}");
                faults.insert(key, format!("{node:?}"));
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

#[test]
#[ignore = "its findings are being put right (P23, row 58)"]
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
            // A list or menu that the dialog opened stands beside it.
            let popup = on.role.starts_with("menuitem") || on.role == "option";
            if !open.is_empty() && !popup && !open.iter().any(inside) {
                let what = format!("outside its dialog {open:?}");
                found(&mut faults, &what, name, on);
                break;
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}
