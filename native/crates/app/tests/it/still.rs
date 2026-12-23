//! Every control keeps its place in the tree. Rune names an element without a key by its position
//! among its siblings, so one that appears before it renames it and all inside it. A press released
//! in the frame that brings such news is lost, and so is a press held on a control without a key.
//!
//! The waits of these tests show each tree they draw to [`watch`], which fails when a control that it
//! has seen is at another place. It sees only what a test draws and then waits for, and cannot tell
//! apart two controls of the same name under the same keys, both there at once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;

use rune::{ElementInfo, Runtime};
use talia_native::app::App;

const ROLES: [&str; 12] = [
    "button",
    "tab",
    "menuitem",
    "menuitemradio",
    "menuitemcheckbox",
    "option",
    "checkbox",
    "radio",
    "switch",
    "textbox",
    "link",
    "combobox",
];

thread_local! {
    /// Where each control of this test was first seen.
    static PLACES: RefCell<HashMap<String, String>> = RefCell::default();
}

/// What the control is, without the places of what has no key.
fn what(element: &ElementInfo) -> String {
    let keys: Vec<&str> = { element.path.split('/') }
        // `#1` is a place; a key that Rune has to mark as one begins with `#!`.
        .filter(|part| !part.starts_with('#') || part.starts_with("#!"))
        .collect();
    let keys = keys.join("/");
    match element.key {
        Some(_) => format!("{} {keys}", element.role),
        None => format!(
            "{} {:?} under {keys}",
            element.role, element.accessible_name
        ),
    }
}

/// For a test that draws one screen after another, each its own.
pub(crate) fn forget() {
    PLACES.with_borrow_mut(HashMap::clear);
}

pub(crate) fn watch(runtime: &Runtime<App>) {
    let mut here: HashMap<String, Option<String>> = HashMap::new();
    for element in runtime.elements() {
        let taken = element.focusable || ROLES.contains(&element.role);
        if !taken || element.exiting || element.inert {
            continue;
        }
        let what = what(&element);
        // Twice the same: which of them is which cannot be said.
        here.entry(what)
            .and_modify(|place| *place = None)
            .or_insert(Some(element.path));
    }
    let moved = PLACES.with_borrow_mut(|places| {
        let mut moved = String::new();
        for (what, place) in here {
            let Some(place) = place else { continue };
            let first = places.entry(what.clone()).or_insert_with(|| place.clone());
            if *first != place {
                writeln!(moved, "{what}\n  was at {first}\n  is at {place}").expect("a string");
            }
        }
        moved
    });
    assert!(
        moved.is_empty(),
        "These controls moved in the tree. Give a key to what comes or goes before them, or to what \
         holds them:\n{moved}"
    );
}
