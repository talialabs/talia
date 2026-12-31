//! What looks at the other browsers of this computer is only reached by a press of the person.

use std::path::Path;

/// `Press` has a private field, so only the file of the buttons can make one, and what looks at a
/// browser or takes from it wants one. This holds the two ways around that shut.
#[test]
fn only_a_press_of_the_person_leads_to_the_browsers_of_this_computer() {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut folders = vec![sources.clone()];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("the sources").flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let words = std::fs::read_to_string(&path).unwrap_or_default();
            let name = path.strip_prefix(&sources).expect("inside").display();
            for what in ["Press(())", "list_now", "read_now", "Computer::this"] {
                if words.contains(what) {
                    found.push(format!("{name}: {what}"));
                }
            }
        }
    }
    found.sort();
    assert_eq!(
        found,
        [
            "app/browser_import.rs: list_now",
            "app/browser_import.rs: read_now",
            "app/outside.rs: Computer::this",
            "browser_import_view.rs: Press(())",
        ]
    );
}
