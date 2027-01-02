//! What a part of `crates/parts` draws is not made by hand a second time. The sources are read.

use std::fs;
use std::path::Path;

use crate::by_hand::listed;
use crate::wake_keys::sources;

/// The files that still make one by hand. A line goes when its file is moved over, and none comes.
const STILL: &[(&str, &str)] = &[
    // In the web app a menu of the two, not a switch: moved with the menus.
    ("issues_view.rs", "switch"),
    // The rows are the checkboxes; the box in them is the part's mark.
    ("theme_collections.rs", "checkbox"),
];

#[test]
fn switches_checkboxes_and_segments_are_the_shared_parts() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        if text.contains("SegmentedControl") {
            wrong.push(format!(
                "{name}: the kit's segments, take Segmented of talia_native_parts::choices"
            ));
        }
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

/// A source without its white space and the lines that are comments.
fn squeezed(text: &str) -> String {
    let code = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    code.flat_map(str::split_whitespace).collect()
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
            // Up to the end of the `use`, with the lists in it.
            let list = list.split(';').next().unwrap_or(list);
            return list.split([',', '{', '}']).any(is);
        }
        is(rest.split([';', '(', ',', ')', '{']).next().unwrap_or(rest))
    })
}

/// Whether a button of the parts gets its help after it is built, where it is never read aloud.
fn helps_too_late(text: &str) -> bool {
    text.split(".build(").skip(1).any(|built| {
        let paints = ["look.paint())", "self.look.paint())", "paint)"];
        let Some(mut chain) = paints.iter().find_map(|paint| built.strip_prefix(paint)) else {
            return false;
        };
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
        "userune_kit::{diff::{Diff},Button};",
    ] {
        assert!(takes_the_kits_button(kits), "{kits}");
    }
    assert!(!takes_the_kits_button("userune_kit::{ButtonVariant,Menu};"));
    assert!(helps_too_late(&squeezed(
        "x.build(look.paint())\n // Why.\n .on_press(|app| app.go())\n .help(name)"
    )));
    assert!(helps_too_late("x.build(paint).key(key).help(name)"));
    assert!(!helps_too_late(
        "x.help(name).build(look.paint()).key(key);y.help(name)"
    ));
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text = squeezed(&text);
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.display();
        if takes_the_kits_button(&text) {
            wrong.push(format!(
                "{name}: the kit's button, take Button or IconButton of talia_native_parts::button"
            ));
        }
        if helps_too_late(&text) {
            wrong.push(format!(
                "{name}: `help` of a part after `build` is never read aloud, set it before"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether `text`, a source without its white space, names the kit's own dialog.
fn takes_the_kits_dialog(text: &str) -> bool {
    text.split("rune_kit::").skip(1).any(|rest| {
        let named = match rest.strip_prefix('{') {
            Some(list) => list.split(';').next().unwrap_or(list),
            None => rest.split([';', ':', '(']).next().unwrap_or(rest),
        };
        named
            .split([',', '{', '}'])
            .any(|one| one == "Dialog" || one.starts_with("Dialogas"))
    })
}

/// One dialog, and one look of what deletes: red words, never a ground that is filled red.
#[test]
fn every_dialog_is_the_shared_one_and_what_deletes_is_never_filled_red() {
    for kits in [
        "userune_kit::{Dialog,TextInput};",
        "userune_kit::Dialog;",
        "rune_kit::Dialog::new(key)",
    ] {
        assert!(takes_the_kits_dialog(kits), "{kits}");
    }
    assert!(!takes_the_kits_dialog(
        "userune_kit::TextInput;usetalia_native_parts::dialog::Dialog;"
    ));
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = squeezed(&fs::read_to_string(&file).expect("a source file"));
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.display();
        if takes_the_kits_dialog(&text) {
            wrong.push(format!(
                "{name}: the kit's dialog, take Dialog or Question of talia_native_parts::dialog"
            ));
        }
        let filled =
            { text.split("Variant::Destructive").skip(1) }.any(|rest| !rest.starts_with("Outline"));
        if filled {
            wrong.push(format!(
                "{name}: a button filled red, take Variant::DestructiveOutline"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How many buttons each file may still make by hand. Fewer is never red, so that changes which
/// never met do not break each other; `scripts/by-hand` lowers the numbers.
/// A role out of an `if` counts too; one that comes from further away is not seen.
pub const BUTTONS: &str = include_str!("buttons_by_hand.txt");

#[test]
fn no_file_makes_more_buttons_by_hand_than_before() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let listed = listed(BUTTONS);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let (now, before) = (
            text.matches(".role(\"button\")").count() + text.matches("{\"button\"}").count(),
            listed.get(&(name.as_str(), "button")).copied().unwrap_or(0),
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

/// The one place that draws a project's icon. It goes by the server and the project's id.
const ICON: &str = "project_setup_view/icon.rs";

/// What draws a sign out of a name, and the files that may: a name is not a project, for a list may
/// call it otherwise and another server may have one of that name.
const BY_NAME: &[(&str, &[&str])] = &[
    (
        "monogram(",
        &[
            ICON,
            // The letters of a sample, and the parts of a form of that name.
            "row_samples_view.rs",
            "group_icon_view.rs",
            // What the form for an icon begins with, and the letters of a group of threads.
            "project_setup_view/picker.rs",
            "app/project_setup/picker.rs",
            "app/thread_groups.rs",
        ],
    ),
    ("project_mark::", &[ICON]),
    (
        "of_archived(",
        // The archive's answer names projects that the list may not have.
        &[ICON, "archive_view.rs"],
    ),
];

/// Where a source without its white space compares a title: a project that was found by it may be
/// another one.
fn finds_by_title(text: &str) -> Option<&str> {
    let of_name = |letter: char| letter.is_alphanumeric() || "_.*&()".contains(letter);
    text.match_indices("==").find_map(|(at, _)| {
        let before = &text[..at];
        let from = before.trim_end_matches(of_name).len();
        let after = &text[at + 2..];
        let to = after.len() - after.trim_start_matches(of_name).len();
        let named = &text[from..at + 2 + to];
        named.contains("title").then_some(named)
    })
}

#[test]
fn a_title_that_is_compared_is_found() {
    for text in [
        "find(|one|one.title==name)",
        "find(|one|name==&*one.title)",
        "|one|title==name",
    ] {
        assert!(finds_by_title(text).is_some(), "{text}");
    }
    assert_eq!(finds_by_title("one.id==project,title:one.title"), None);
}

#[test]
fn a_projects_icon_is_drawn_by_its_server_and_its_id() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = squeezed(&fs::read_to_string(&file).expect("a source file"));
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        for (call, may) in BY_NAME {
            let listed = may.contains(&name.as_str());
            if text.contains(call) && !listed {
                wrong.push(format!(
                    "{name}: `{call}` makes a project's sign out of its name, take \
                     project_setup_view::icon::on (server and project) or ::of (its screen)"
                ));
            }
        }
        let draws = ["icon::on(", "icon::of(", "icon::mark("];
        if (name == ICON || draws.iter().any(|call| text.contains(call)))
            && let Some(found) = finds_by_title(&text)
        {
            wrong.push(format!(
                "{name}: `{found}` looks for something by its title, in a file that draws projects' \
                 icons: go by the project's id"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How many menus, lists of choices and rows of them each file may still make by hand, as with
/// [`BUTTONS`]; `scripts/by-hand` lowers the numbers.
pub const MENUS: &str = include_str!("menus_by_hand.txt");

/// What `scripts/by-hand` counts too: the roles, and how a source gives one.
fn menus_by_hand(text: &str) -> usize {
    let roles = [
        "menu",
        "listbox",
        "menuitem",
        "menuitemradio",
        "menuitemcheckbox",
        "option",
    ];
    let of = |role: &str| {
        [
            format!(".role(\"{role}\")"),
            format!(".surface(\"{role}\")"),
            format!("{{\"{role}\"}}"),
            format!("=>\"{role}\""),
            format!(",at,\"{role}\")"),
        ]
        .iter()
        .map(|form| text.matches(form.as_str()).count())
        .sum::<usize>()
    };
    roles.into_iter().map(of).sum()
}

#[test]
fn no_file_makes_more_menus_by_hand_than_before() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let listed = listed(MENUS);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let now = menus_by_hand(&text);
        let before = listed.get(&(name.as_str(), "menu")).copied().unwrap_or(0);
        if now > before {
            wrong.push(format!(
                "{name}: {now} menus, lists and rows by hand, {before} before: take \
                 talia_native_parts::menu or ::select. A file that was renamed or split takes its \
                 number with it, there by hand"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
