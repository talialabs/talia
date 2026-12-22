//! Changed files, their diffs, commits and pull requests.

use rune::{Key, KeyEvent};
use talia_native::app::App;
use talia_native::app::right::Surface;

use crate::{scene, settle};

fn says(runtime: &rune::Runtime<talia_native::app::App>, label: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| one.label.as_deref() == Some(label))
}

#[test]
fn a_finished_turn_says_how_many_lines_it_changed() {
    assert!(says(&scene("tools"), "9 additions, 4 deletions"));
    // A turn that only answered says nothing of lines.
    assert!(!says(&scene("long"), "0 additions, 0 deletions"));
}

#[test]
fn the_row_of_the_changes_opens_the_panel_and_its_last_tab_closes_it() {
    let mut runtime = scene("tools");
    assert!(runtime.find("right-panel").is_none());
    runtime.click("changes");
    settle(&mut runtime);
    assert!(runtime.find("right-panel").is_some());
    assert!(runtime.find("tab:diff").is_some());
    // The panel is where the card was.
    assert!(runtime.find("details").is_none());
    runtime.click("tab:diff/close");
    settle(&mut runtime);
    assert!(runtime.find("right-panel").is_none());
    assert!(runtime.find("details").is_some());
}

#[test]
fn tabs_are_switched_closed_and_kept_with_their_thread() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Diff);
        main.open_surface(Surface::File("src/signal.rs".to_owned()));
        // Opening what is there only shows it.
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    let tabs = |runtime: &rune::Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let (all, shown) = main.panel_tabs().expect("the panel");
        let all: Vec<String> = all.iter().map(Surface::title).collect();
        (all, shown.map(Surface::title))
    };
    let all = vec!["Diff".to_owned(), "signal.rs".to_owned()];
    assert_eq!(tabs(&runtime), (all.clone(), Some("Diff".to_owned())));
    runtime.click("tab:file:src/signal.rs");
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), (all, Some("signal.rs".to_owned())));

    // Another thread has its own panel.
    runtime.click("t4/card");
    settle(&mut runtime);
    assert!(runtime.find("right-panel").is_none());
    runtime.click("t1/card");
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("file:src/signal.rs");
    });
    assert_eq!(
        tabs(&runtime),
        (vec!["Diff".to_owned()], Some("Diff".to_owned()))
    );
}

#[test]
fn keys_open_and_close_the_panel() {
    let mut runtime = scene("tools");
    let press = |runtime: &mut rune::Runtime<App>, letter: &str| {
        let mut event = KeyEvent::from(Key::Text(letter.to_owned()));
        event.mods.ctrl = true;
        runtime.key(event);
        settle(runtime);
    };
    press(&mut runtime, "d");
    assert!(runtime.find("tab:diff").is_some());
    press(&mut runtime, "d");
    assert!(runtime.find("right-panel").is_none());
    press(&mut runtime, "d");
    press(&mut runtime, "w");
    assert!(runtime.find("right-panel").is_none());
}
