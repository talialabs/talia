//! What a part of `crates/parts` draws is not made by hand a second time. The sources are read.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::wake_keys::sources;

/// The files that still make one by hand. A line goes when its file is moved over, and none comes.
const STILL: &[(&str, &str)] = &[
    // In the web app a menu of the two, not a switch: moved with the menus.
    ("issues_view.rs", "switch"),
    // The rows are the checkboxes; the box in them is the part's mark.
    ("theme_collections.rs", "checkbox"),
];

#[test]
fn switches_and_checkboxes_are_the_shared_parts() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        for (built, part) in [("Switch", "switch"), ("Checkbox", "checkbox")] {
            let ours = format!("talia_native_parts::{part}::");
            if text.contains(&format!("{built}::new(")) && !text.contains(&ours) {
                wrong.push(format!(
                    "{name}: the kit's {part}, take talia_native_parts::{part}"
                ));
            }
        }
        for kind in ["switch", "checkbox"] {
            let made = text.contains(&format!(".role(\"{kind}\")"));
            let listed = STILL.contains(&(name.as_str(), kind));
            if made && !listed {
                wrong.push(format!(
                    "{name}: a {kind} by hand, take talia_native_parts::{kind}"
                ));
            } else if listed && !made {
                wrong.push(format!(
                    "{name}: no {kind} by hand now, take its line out of STILL"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether `text`, a source without its white space, names the kit's button or icon button.
fn takes_the_kits_button(text: &str) -> bool {
    let is = |word: &str| {
        let name = word.split("::").next().unwrap_or(word);
        ["Button", "IconButton"].iter().any(|kits| {
            name == *kits
                || name
                    .strip_prefix(kits)
                    .is_some_and(|new| new.starts_with("as"))
        })
    };
    text.split("rune_kit::").skip(1).any(|rest| {
        if let Some(list) = rest.strip_prefix('{') {
            return list.split('}').next().unwrap_or(list).split(',').any(is);
        }
        is(rest.split([';', '(', ',', ')', '{']).next().unwrap_or(rest))
    })
}

/// Whether a button of the parts gets its help after it is built, where it is never read aloud.
fn helps_too_late(text: &str) -> bool {
    text.split(".build(look.paint())").skip(1).any(|mut chain| {
        while let Some((call, rest)) = chain.strip_prefix('.').and_then(|one| one.split_once('(')) {
            if call == "help" {
                return true;
            }
            let mut open = 1;
            let end = rest.find(|one| {
                open += i32::from(one == '(') - i32::from(one == ')');
                open == 0
            });
            let Some(end) = end else { return false };
            chain = &rest[end + 1..];
        }
        false
    })
}

#[test]
fn every_button_with_words_or_an_icon_is_the_shared_part() {
    for kits in [
        "userune_kit::{Button,Menu};",
        "userune_kit::{ButtonasKitButton,TextInput};",
        "rune_kit::IconButton::new(icon)",
        "userune_kit::Button;",
    ] {
        assert!(takes_the_kits_button(kits), "{kits}");
    }
    assert!(!takes_the_kits_button("userune_kit::{ButtonVariant,Menu};"));
    assert!(helps_too_late(
        "x.build(look.paint()).on_press(|app|app.go()).help(name)"
    ));
    assert!(!helps_too_late(
        "x.help(name).build(look.paint()).key(key);y.help(name)"
    ));
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.display();
        if takes_the_kits_button(&text) {
            wrong.push(format!(
                "{name}: the kit's button, take Button or IconButton of talia_native_parts::button"
            ));
        }
        if helps_too_late(&text) {
            wrong.push(format!(
                "{name}: `help` after `build` is never read aloud, set it before"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How many buttons each file may still make by hand: `file count`. Fewer is never red, so that
/// changes which never met do not break each other; `scripts/buttons-by-hand` lowers the numbers.
/// A role out of an `if` counts too; one that comes from further away is not seen.
const BUTTONS: &str = include_str!("buttons_by_hand.txt");

#[test]
fn no_file_makes_more_buttons_by_hand_than_before() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let listed: BTreeMap<String, usize> = BUTTONS
        .lines()
        .map(|line| {
            let (name, count) = line.split_once(' ').expect("a file and its number");
            (name.to_owned(), count.parse().expect("a number"))
        })
        .collect();
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let (now, before) = (
            text.matches(".role(\"button\")").count() + text.matches("{\"button\"}").count(),
            listed.get(&name).copied().unwrap_or(0),
        );
        if now > before {
            wrong.push(format!(
                "{name}: {now} buttons by hand, {before} before: take Button or IconButton of \
                 talia_native_parts::button. A whole row or card that is pressed is no such \
                 button: raise its number in buttons_by_hand.txt. A file that was renamed or \
                 split takes its number with it, there by hand"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
