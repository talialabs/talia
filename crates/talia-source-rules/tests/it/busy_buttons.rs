//! A button that is switched off while its own press is carried out loses the keyboard of whoever
//! pressed it: the next Tab begins at the top of the window. `busy` of the shared button keeps it.
//! The app's sources are read. Only the words in the brackets of `disabled` are: work behind another
//! name (`!form.ready()`, `!usable`) or in the parameter of a helper is not seen.

use std::fs;
use std::path::Path;

use crate::wake_keys::sources;

/// What a condition is called that says something goes on.
const WORK: &[&str] = &[
    "adding",
    "adopting",
    "asked",
    "asking",
    "busy",
    "checking",
    "connecting",
    "creating",
    "downloading",
    "downloads",
    "forgetting",
    "importing",
    "imports",
    "installing",
    "loading",
    "merging",
    "pending",
    "posting",
    "preparing",
    "reading",
    "reclaiming",
    "refreshing",
    "removing",
    "running",
    "saving",
    "sending",
    "stopping",
    "updating",
    "working",
];

/// The files with buttons that are off for what another one does, how many, and which.
const KNOWN: &[(&str, usize, &str)] = &[
    ("access_view.rs", 1, "the presets while the link is made"),
    (
        "actions.rs",
        2,
        "still to be moved: \"Delete\" and \"Save\" of an action",
    ),
    (
        "browser_import_view.rs",
        1,
        "\"Add profile\" during an import that another button began",
    ),
    (
        "first_run_view.rs",
        6,
        "still to be moved: the imports; the others stand beside them",
    ),
    ("git_actions.rs", 1, "still to be moved: the commit"),
    (
        "git_actions/pull.rs",
        1,
        "\"Load new commits\", which goes with its press, during another read or the merge",
    ),
    (
        "guest_share_view.rs",
        1,
        "\"Cancel\" while the link is made",
    ),
    (
        "issues_view.rs",
        2,
        "\"Cancel\", and the field, beside what is saved",
    ),
    (
        "link_card.rs",
        2,
        "still to be moved: \"Decline\" and \"Review\"",
    ),
    (
        "link_several_view.rs",
        3,
        "still to be moved; the list of levels while the links are made",
    ),
    (
        "linking_view.rs",
        4,
        "still to be moved: \"Forget\" and \"Reconnect\"; the others stand beside them",
    ),
    (
        "media.rs",
        1,
        "the download of a file whose message is on its way",
    ),
    (
        "pasted_view.rs",
        5,
        "what else can be done with a key while it is saved",
    ),
    ("plan.rs", 1, "\"Cancel\" beside what is saved"),
    (
        "project_setup_view/actions.rs",
        2,
        "what opens a form or a question while another change is saved",
    ),
    (
        "publish_view.rs",
        1,
        "\"Push\", whose press closes its dialog, during other work in the folder",
    ),
    (
        "pull_checks_view.rs",
        1,
        "the ways of merging during the merge",
    ),
    ("pull_edit_view.rs", 1, "\"Cancel\" beside what is saved"),
    (
        "pull_stack_view.rs",
        1,
        "the choice of a way during another action",
    ),
    ("pull_talk_view.rs", 1, "\"Cancel\" beside what is saved"),
    (
        "queue_view.rs",
        2,
        "\"Cancel\" beside what is saved, and \"Send now\" while the turn stops",
    ),
    (
        "secret_card.rs",
        2,
        "the eye and \"Decline\" beside what is saved",
    ),
    (
        "sessions_view.rs",
        3,
        "the choice of sessions during their import",
    ),
    (
        "shortcuts_view.rs",
        1,
        "\"Add keybinding\" while its line is open",
    ),
    (
        "theme_search_view.rs",
        2,
        "the searches while a theme is installed",
    ),
    (
        "thread_groups_view.rs",
        2,
        "\"Cancel\" and the groups on offer beside what is saved",
    ),
    ("thread_menu_view.rs", 1, "\"Cancel\" beside what is saved"),
    ("voice_keys_view.rs", 1, "\"Cancel\" beside what is saved"),
];

/// What stands in the brackets that were opened just before, and what comes after them.
fn inside(text: &str) -> Option<(&str, &str)> {
    let (mut open, mut quoted, mut escaped) = (1, false, false);
    for (at, one) in text.char_indices() {
        match one {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '(' if !quoted => open += 1,
            ')' if !quoted => open -= 1,
            _ => {}
        }
        if open == 0 {
            return Some((&text[..at], &text[at + 1..]));
        }
    }
    None
}

/// The conditions of the shared buttons in `text`, a source without its white space, that are off
/// while something goes on and do not say what they do while that is their own work.
fn off_at_work(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (at, call) in text.match_indices(".disabled(") {
        let Some((off, mut chain)) = inside(&text[at + call.len()..]) else {
            continue;
        };
        let mut words = off.split(|one: char| !one.is_ascii_alphabetic());
        if !words.any(|word| WORK.contains(&word)) {
            continue;
        }
        while let Some((name, rest)) = chain.strip_prefix('.').and_then(|one| one.split_once('(')) {
            if name == "busy" || name == "loading" {
                break;
            }
            let Some((with, after)) = inside(rest) else {
                break;
            };
            // Only the shared parts are built with a paint. A field takes the kit.
            if name == "build" {
                if with.ends_with("paint()") || with == "paint" {
                    found.push(off);
                }
                break;
            }
            chain = after;
        }
    }
    found
}

#[test]
fn a_button_whose_own_work_goes_on_keeps_the_keyboard() {
    for (source, count) in [
        (
            "Button::new(words).disabled(form.saving||empty).build(look.paint())",
            1,
        ),
        (
            "small(words).disabled(main.is_saving_at(place)).size(x(1)).build(look.paint())",
            1,
        ),
        (
            "Button::new(words).disabled(saving).busy(saving).build(look.paint())",
            0,
        ),
        (
            "Button::new(words).disabled(empty).busy(saving).build(look.paint())",
            0,
        ),
        ("Button::new(words).disabled(empty).build(look.paint())", 0),
        ("TextInput::new(field).disabled(saving).build(&look.kit)", 0),
    ] {
        assert_eq!(off_at_work(source).len(), count, "{source}");
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for (file, ..) in KNOWN {
        if !folder.join(file).is_file() {
            wrong.push(format!("{file}: in KNOWN, and no longer there"));
        }
    }
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let code = { text.lines() }.filter(|line| !line.trim_start().starts_with("//"));
        let text: String = code.flat_map(str::split_whitespace).collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let known = KNOWN.iter().find(|(file, ..)| *file == name);
        let known = known.map_or(0, |(_, count, _)| *count);
        let found = off_at_work(&text);
        if found.len() != known {
            wrong.push(format!(
                "{name}: {} and not {known}: {found:?}",
                found.len()
            ));
        }
    }
    wrong.sort();
    assert!(
        wrong.is_empty(),
        "{wrong:#?}\nA button that is off while its own work goes on says `.busy(…)` after \
         `.disabled(…)`. One that is off for what another one does is counted in KNOWN: \
         correct the number there when one comes or goes."
    );
}
