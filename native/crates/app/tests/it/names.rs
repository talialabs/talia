//! What a screen reader is given on every screen there is a scene of: nothing that can be pressed
//! or typed into goes without a name or a role, every dialog is named and holds the keyboard.

use std::collections::{BTreeMap, HashMap, HashSet};

use rune::a11y::Role;
use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::scenes;
use talia_native_parts::{menu, searched};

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

/// Why the "+" beside a line of a diff and of a file says nothing. The web app's has no hint either.
const LINE_BY_LINE: &str =
    "it goes along with the pointer: a hint would be over the code all the time";

/// Buttons without words that say nothing to the pointer, by their key, each with why.
const SILENT: &[(&str, &str)] = &[
    ("plus", LINE_BY_LINE),
    ("comment-line", LINE_BY_LINE),
    (
        "add-back",
        "the keyboard can begin at it: the hint would show as the dialog opens",
    ),
    (
        "overview-rail",
        "the list of the messages opens under the pointer",
    ),
    (
        "image-",
        "a small picture in a text: it is no sign, and a press shows it large",
    ),
];

/// Whether it is a button of a sign alone that says nothing to the pointer resting on it. A sign
/// inside something that has a hint itself is not seen: that hint is shown there.
fn silent(element: &ElementInfo, all: &[ElementInfo]) -> bool {
    let [_, _, width, height] = element.rect;
    let button = matches!(element.role, "button" | "link");
    if !button || width > 40.0 || height > 40.0 || width * height <= 0.0 {
        return false;
    }
    let key = element.key.as_deref().unwrap_or_default();
    if SILENT
        .iter()
        .any(|(one, _)| key == *one || one.ends_with('-') && key.starts_with(one))
    {
        return false;
    }
    let holds = |outer: &str, inner: &str| {
        { inner.strip_prefix(outer) }.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let says = |words: &Option<String>| words.as_deref().is_some_and(|one| !one.trim().is_empty());
    // The cross that the keyboard begins at has no hint, which would pop up as the dialog opens.
    // So it is with the kit's dialogs, too.
    let begins = element.accessible_name.as_deref() == Some("Close") && { all.iter() }
        .any(|one| dialog(one) && holds(&one.path, &element.path));
    !begins
        && !all.iter().any(|one| {
            holds(&element.path, &one.path) && (says(&one.text) || says(&one.help))
                || says(&one.help) && holds(&one.path, &element.path)
        })
}

/// What only hands the keyboard on: to a row, or past the end of a list.
const HAND_ON: [&str; 3] = [menu::UP, menu::DOWN, searched::AFTER_ALL];

#[test]
fn every_control_and_dialog_of_every_scene_has_a_name() {
    let mut faults = BTreeMap::new();
    for (name, _) in scenes::ALL {
        still::forget();
        let runtime = scene(name);
        let elements = runtime.elements();
        let tree = runtime.accessibility_tree();
        let met: HashSet<&str> = { tree.nodes.iter() }
            .filter_map(|(_, node)| node.author_id())
            .collect();
        for element in &elements {
            if element.exiting || element.inert {
                continue;
            }
            // These only hand the keyboard on. They need no name, as no reader meets them.
            let hands_on = { element.key.as_deref() }.filter(|key| HAND_ON.contains(key));
            if let Some(key) = hands_on {
                if met.contains(key) {
                    found(&mut faults, "met by a reader", name, element);
                }
                continue;
            }
            // A field's words are asked of the tree: a secret one has no name among the elements.
            if element.role == "textbox" {
                continue;
            }
            // Before what follows: a sign without the keyboard inside a named row is pressed, too.
            if silent(element, &elements) {
                found(&mut faults, "says nothing to the pointer", name, element);
            }
            // A backdrop is hidden from readers (a press outside closes; Escape does the same),
            // and what is drawn inside a named control is a part of it.
            let backdrop = element
                .key
                .as_deref()
                .is_some_and(|key| key.ends_with("-scrim"));
            let part = { elements.iter() }.any(|one| {
                let inside = element.path.strip_prefix(one.path.as_str());
                named(one) && inside.is_some_and(|rest| rest.starts_with('/'))
            });
            if !element.focusable && (backdrop || part) {
                continue;
            }
            let control = CONTROLS.contains(&element.role);
            if (element.focusable || control || dialog(element)) && !named(element) {
                found(&mut faults, "no name", name, element);
            }
            if element.focusable && element.role.is_empty() {
                found(&mut faults, "no role", name, element);
            }
        }
        // A screen reader says a field's name, or without one what stands in it while it is empty.
        let fields = { tree.nodes.iter() }.filter(|(_, node)| typed_into(node.role()));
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

// In parts, which run beside each other: together they press forty keys in every dialog.
#[test]
fn a_dialog_does_not_let_the_keyboard_out_part_1() {
    the_keyboard_stays_in_dialogs(0);
}

#[test]
fn a_dialog_does_not_let_the_keyboard_out_part_2() {
    the_keyboard_stays_in_dialogs(1);
}

#[test]
fn a_dialog_does_not_let_the_keyboard_out_part_3() {
    the_keyboard_stays_in_dialogs(2);
}

#[test]
fn a_dialog_does_not_let_the_keyboard_out_part_4() {
    the_keyboard_stays_in_dialogs(3);
}

#[test]
fn a_dialog_does_not_let_the_keyboard_out_part_5() {
    the_keyboard_stays_in_dialogs(4);
}

/// Parts of [`the_keyboard_stays_in_dialogs`]. Every scene is in one, whatever their number. A
/// light and a dark scene stand together in the list, so an odd number shares them out evenly.
const PARTS: usize = 5;

fn the_keyboard_stays_in_dialogs(part: usize) {
    let mut faults = BTreeMap::new();
    for (name, _) in scenes::ALL.iter().skip(part).step_by(PARTS) {
        still::forget();
        let mut runtime = scene(name);
        // Not the card that stands by what is pointed at, nor what stands within one pane: the
        // rest of the window stays in use beside them, as in the web app.
        let holds = |element: &&ElementInfo| {
            !element.path.ends_with("-card-card")
                && !element.path.contains("/panel/")
                // Nor a question of SSH that came while somebody typed: see the test below.
                && !element.path.ends_with(SSH_ASIDE)
                // Nor the warning that stands in the place of the Labs page: see the test below.
                && !element.path.ends_with(LABS_WARNING)
        };
        let dialogs = |elements: &[ElementInfo]| {
            { elements.iter() }
                .filter(|element| dialog(element) && !element.exiting && !element.inert)
                .filter(holds)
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

/// Where a question of SSH that stands aside is. One that holds the keyboard is in `ssh-asks:<id>`.
const SSH_ASIDE: &str = "/ssh-asks/ssh-question";

/// It came while somebody typed, and nothing behind it is held back (`ssh_view::aside`): Tab goes
/// to it and also on through the page.
#[test]
fn tab_reaches_a_question_of_ssh_at_the_side_and_the_page_behind_it() {
    for name in ["ssh-aside", "ssh-aside-dark"] {
        still::forget();
        let mut runtime = scene(name);
        let (mut card, mut page) = (false, false);
        for _ in 0..40 {
            runtime.key(KeyEvent::from(Key::Tab));
            settle(&mut runtime);
            let all = runtime.elements();
            let Some(on) = all.iter().find(|element| element.focused) else {
                continue;
            };
            card |= on.path.contains(&format!("{SSH_ASIDE}/"));
            page |= on.path.contains("/pairing/by-code/");
        }
        assert!(card && page, "{name}: the question {card}, the page {page}");
    }
}

/// Where the warning before Labs is.
const LABS_WARNING: &str = "/page-body/settings-labs/#0/labs-warning";

/// It is a part of its page, as in the web app, where it is a plain `section` with the role of a
/// dialog (`LabsWarning`): one can go back from there without an answer, also with the keyboard.
#[test]
fn tab_goes_between_the_warning_before_labs_and_the_way_back() {
    fn reaches(runtime: &mut Runtime<App>, back: bool, part: &str) -> bool {
        (0..40).any(|_| {
            let mut key = KeyEvent::from(Key::Tab);
            key.mods.shift = back;
            runtime.key(key);
            settle(runtime);
            let all = runtime.elements();
            all.iter().any(|one| one.focused && one.path.contains(part))
        })
    }
    const WAY_BACK: &str = "/settings-head/settings-back";
    for name in ["settings-labs", "settings-labs-dark"] {
        still::forget();
        let mut runtime = scene(name);
        assert!(reaches(&mut runtime, false, WAY_BACK), "{name}");
        for button in ["labs-back", "labs-accept"] {
            let button = format!("/{button}");
            assert!(reaches(&mut runtime, false, &button), "{name}: {button}");
        }
        assert!(reaches(&mut runtime, true, WAY_BACK), "{name}: from it");
    }
}

#[test]
fn a_list_of_every_scene_has_rows_a_reader_can_count() {
    let mut faults = BTreeMap::new();
    for (name, _) in scenes::ALL {
        still::forget();
        let runtime = scene(name);
        let nodes: HashMap<_, _> = runtime.accessibility_tree().nodes.into_iter().collect();
        let lists = { nodes.values() }
            .filter(|node| matches!(node.role(), Role::List | Role::ListBox | Role::Menu));
        for list in lists {
            let mut within = list.children().to_vec();
            let (mut rows, mut words, mut said, mut status) = (false, None, 0, false);
            while let Some(id) = within.pop() {
                let Some(node) = nodes.get(&id) else {
                    continue;
                };
                rows |= matches!(
                    node.role(),
                    Role::ListItem
                        | Role::ListBoxOption
                        | Role::MenuItem
                        | Role::MenuItemCheckBox
                        | Role::MenuItemRadio
                        | Role::MenuListOption
                );
                status |= node.role() == Role::Status;
                let here = node.label().or_else(|| node.value());
                said += u32::from(here.is_some());
                words = words.or(here);
                within.extend_from_slice(node.children());
            }
            // One line alone says that there is nothing, or a status without any row, as in the model
            // picker of a provider that is not ready; the lines of a diff are the kit's.
            let lines = list.label() == Some("Diff");
            let note = said == 1 || status;
            if let Some(words) = words.filter(|_| !rows && !lines && !note) {
                let key = format!("{:?} {:?} with {words:?}", list.role(), list.label());
                faults.entry(key).or_insert(*name);
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}
