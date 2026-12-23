//! "Fold each turn's work": a finished turn is one line, which opens.

use talia_native::app::App;

use crate::window::main_of;
use crate::{scene_with, settle};
use rune::Runtime;
use talia_native::{SIZE, scenes};

fn turns(folder: &std::path::Path) -> Runtime<App> {
    scene_with(folder.to_path_buf(), "turn-fold", SIZE, || scenes::NOW)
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
    let paths: Vec<String> = { runtime.elements().iter() }
        .map(|one| one.path.to_string())
        .collect();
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
