//! The walk of `walk.rs` over the screens of some files alone. The one over all screens is among the
//! slowest tests and does not run for a pull request; this one runs there for the files with
//! made-up data that it changes, and for those of the views it changes (`scripts/ci-plan`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use talia_native::scenes;

use crate::is_long;
use crate::walk::{press_all, screens};

/// The files, as `offline_scenes.rs updates_scenes.rs`.
const FILES: &str = "TALIA_WALK_SCENES";

/// 24 screens took 82 seconds at GitHub, so these take about four minutes.
const MOST: usize = 60;

fn source(file: &str) -> String {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    fs::read_to_string(folder.join(file)).unwrap_or_else(|error| panic!("{file}: {error}"))
}

/// The entries of a list of scenes, `("name", what it shows)`: each name with the text up to the next.
fn entries<'a>(text: &'a str, known: &BTreeSet<&str>) -> Vec<(&'a str, &'a str)> {
    let starts: Vec<(usize, &str)> = { text.match_indices('(') }
        .filter_map(|(at, _)| {
            let name = text[at + 1..].trim_start().strip_prefix('"')?;
            let name = &name[..name.find('"')?];
            known.contains(name).then_some((at, name))
        })
        .collect();
    let ends = starts.iter().skip(1).map(|(at, _)| *at).chain([text.len()]);
    { starts.iter().zip(ends) }
        .map(|(&(at, name), end)| (name, &text[at..end]))
        .collect()
}

/// Whether the text names something of this module, and not of one whose name only ends the same.
fn names_module(text: &str, module: &str) -> bool {
    let path = format!("{module}::");
    { text.match_indices(&path) }.any(|(at, _)| {
        !text[..at].ends_with(|before: char| before.is_alphanumeric() || before == '_')
    })
}

/// The scenes of a file: those of its own list, and those of the common list that are drawn by it.
fn scenes_of(file: &str, common: &str, known: &BTreeSet<&str>) -> BTreeSet<String> {
    let module = file.strip_suffix(".rs").expect("a source file");
    let text = source(file);
    let own = entries(&text, known).into_iter().map(|(name, _)| name);
    let drawn = { entries(common, known).into_iter() }
        .filter(|(_, shows)| names_module(shows, module))
        .map(|(name, _)| name);
    own.chain(drawn).map(str::to_owned).collect()
}

fn known() -> BTreeSet<&'static str> {
    scenes::ALL.iter().map(|(name, _)| *name).collect()
}

/// Whether these are scenes, and every walk leaves out each of them on purpose.
fn left_out(scenes: &BTreeSet<String>) -> bool {
    !scenes.is_empty() && scenes.iter().all(|name| is_long(name))
}

#[test]
fn every_scene_is_found_by_the_file_it_stands_in() {
    let (known, common) = (known(), source("scenes.rs"));
    let mut found: BTreeSet<String> = { entries(&common, &known).into_iter() }
        .map(|(name, _)| name.to_owned())
        .collect();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let walked: BTreeSet<_> = screens().collect();
    let mut empty = Vec::new();
    for entry in fs::read_dir(folder).expect("the folder of the sources") {
        let file = entry.expect("an entry").file_name();
        let file = file.to_string_lossy();
        if !file.ends_with("_scenes.rs") {
            continue;
        }
        let here = scenes_of(&file, &common, &known);
        // One with dark scenes alone has nothing to press either.
        let none = !here.iter().any(|name| walked.contains(name.as_str()));
        if none && !left_out(&here) && !source(&file).contains("ALL: &[(&str, Scene)] = &[];") {
            empty.push(file.into_owned());
        }
        found.extend(here);
    }
    let lost: Vec<_> = { known.iter() }
        .filter(|name| !found.contains(**name))
        .collect();
    assert!(lost.is_empty(), "in no file: {lost:?}");
    assert!(
        empty.is_empty(),
        "files without a scene that is walked: {empty:?}"
    );
}

#[test]
#[ignore = "for what a pull request changes, named in TALIA_WALK_SCENES"]
fn every_control_of_the_changed_screens_does_something() {
    let files = std::env::var(FILES).expect("the names of the files in TALIA_WALK_SCENES");
    assert!(!files.trim().is_empty(), "TALIA_WALK_SCENES names no file");
    let (known, common) = (known(), source("scenes.rs"));
    // In the order of the files: those that are changed themselves are named first.
    let (mut changed, mut walked) = (BTreeSet::<String>::new(), Vec::new());
    for file in files.split_whitespace() {
        let here = scenes_of(file, &common, &known);
        walked.extend(screens().filter(|name| here.contains(*name) && !changed.contains(*name)));
        changed.extend(here);
    }
    let left = walked.split_off(walked.len().min(MOST));
    if !left.is_empty() {
        println!(
            "changed screens: {} more are left to the complete run, {MOST} is the most here: {}",
            left.len(),
            left.join(" ")
        );
    }
    println!("changed screens: {} pressed, of {files}", walked.len());
    let (pressed, dead) = press_all(walked.into_iter());
    println!("changed screens: {pressed} presses");
    // A file whose list is empty has none, nor has one of long threads alone. The test above allows it
    // for no other.
    assert!(
        pressed > 0 || changed.is_empty() || left_out(&changed),
        "nothing was pressed on the screens of {files}"
    );
    for (control, screens) in &dead {
        for screen in screens {
            println!("error: on the screen {screen:?} a press on {control} does nothing");
        }
    }
    assert!(
        dead.is_empty(),
        "{} of the controls do nothing. One that is right to do nothing on its screen gets its reason in EXPECTED_ON of tests/it/walk.rs, for that screen alone.",
        dead.len()
    );
}
