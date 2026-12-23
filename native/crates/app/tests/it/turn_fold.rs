//! "Fold each turn's work": a finished turn is one line, which opens.

use talia_native::app::App;

use crate::window::main_of;
use crate::{scene_with, settle};
use rune::Runtime;
use talia_native::{SIZE, scenes};

fn turns(folder: &std::path::Path) -> Runtime<App> {
    // Tall enough for all of it, so the first turn's line can be pressed without scrolling.
    let tall = (SIZE.0, 2_000.0);
    scene_with(folder.to_path_buf(), "turn-fold", tall, || scenes::NOW)
}

fn rows(runtime: &Runtime<App>) -> Vec<String> {
    { main_of(runtime).rows.iter() }
        .map(|entry| entry.row.key().to_owned())
        .collect()
}

#[test]
fn a_finished_turn_is_one_line_that_opens_and_a_failed_one_starts_open() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = turns(home.path());
    let shut = rows(&runtime);
    for key in ["turn-fold:r1", "turn-fold:r2", "turn-fold:r3"] {
        assert!(shut.iter().any(|row| row == key), "{shut:?}");
    }
    assert!(
        !shut.iter().any(|row| row == "look" || row == "draw"),
        "{shut:?}"
    );
    // The one that failed tells why without being opened, and the running one is not folded.
    assert!(!shut.iter().any(|row| row == "turn-fold:r4"), "{shut:?}");
    for words in ["Stopped by you.", "The provider closed the connection."] {
        let shown = format!("{:?}", runtime.elements());
        assert!(shown.contains(words), "no {words}");
    }
    let elements = runtime.elements();
    let paths: Vec<String> = elements.iter().map(|one| one.path.to_string()).collect();
    let fold = { paths.iter() }
        .find(|path| path.contains("turn-fold:r1") && path.ends_with("/fold"))
        .unwrap_or_else(|| panic!("no line of the first turn in {paths:#?}"))
        .clone();
    runtime.click(&fold);
    settle(&mut runtime);
    let opened = rows(&runtime);
    assert!(
        opened
            .iter()
            .any(|row| row == "group:look" || row == "look"),
        "{opened:?}"
    );
    runtime.click(&fold);
    settle(&mut runtime);
    assert_eq!(rows(&runtime), shut);
}

#[test]
fn a_running_turns_work_stands_under_its_line_which_opens_it() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = turns(home.path());
    let shut = rows(&runtime);
    let at = |rows: &[String], key: &str| rows.iter().position(|row| row == key);
    // Only the end of the work shows, under the line, and none of it is grouped.
    assert!(at(&shut, "working") < at(&shut, "dates"), "{shut:?}");
    assert!(
        at(&shut, "dates").is_some() && at(&shut, "tides").is_none(),
        "{shut:?}"
    );
    let elements = runtime.elements();
    let line = { elements.iter() }
        .map(|one| one.path.to_string())
        .find(|path| path.ends_with("/history"))
        .expect("the running turn's line");
    runtime.click(&line);
    settle(&mut runtime);
    let open = rows(&runtime);
    assert!(at(&open, "working") < at(&open, "tides"), "{open:?}");
    runtime.click(&line);
    settle(&mut runtime);
    assert_eq!(rows(&runtime), shut);
}

/// While the thread stands at a limit the strip says it, and the turn's line only how it ended.
#[test]
fn a_turn_a_limit_ended_says_so_once() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_with(home.path().to_path_buf(), "limited", SIZE, || scenes::NOW);
    let shown = |runtime: &Runtime<App>| -> Vec<String> {
        (runtime.elements().iter())
            .filter(|one| !one.exiting)
            .flat_map(|one| [one.label.as_deref(), one.text.as_deref()])
            .flatten()
            .map(str::to_owned)
            .collect()
    };
    for switch in [false, true] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.keep_preference("turnWorkFoldEnabled", switch.into());
        });
        settle(&mut runtime);
        let shown = shown(&runtime).join("\n");
        assert!(runtime.find("limit-line").is_some());
        assert_eq!(shown.contains("Limited at"), switch, "{shown}");
        assert!(!shown.contains("rate limit reached"), "{shown}");
        assert!(!shown.contains("This turn is paused"), "{shown}");
    }
}
