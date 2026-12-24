//! What a part of `crates/parts` draws is not made by hand a second time. The sources are read.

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
