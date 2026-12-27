//! "Navigation entries": which pages have a button in the bottom row of the sidebar.

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::app::settings::Page as Settings;
use talia_native::scenes::NOW;
use talia_native_client::Store;
use talia_native_client::navigation_entries::HIDDEN;

use crate::appearance::click;
use crate::pulls::press;
use crate::window::main_of;
use crate::{scene, settle};

const TRIGGER: &str = "navigation-entries-menu-trigger";
const RESET: &str = "reset-navigation-entries";

/// Each page with its button and its line in the menu.
const ENTRIES: [(Page, &str, &str); 4] = [
    (Page::Pulls, "open-pulls", "navigation-entry:Pull requests"),
    (Page::Issues, "open-issues", "navigation-entry:Issues"),
    (
        Page::Workflows,
        "open-workflows",
        "navigation-entry:Workflows",
    ),
    (Page::Usage, "open-usage", "navigation-entry:Usage"),
];

fn workflows(runtime: &mut Runtime<App>, on: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["workflowsEnabled"] = json!(on);
        main.set_config(&config);
    });
    settle(runtime);
}

fn general() -> Runtime<App> {
    let mut runtime = scene("settings-general");
    workflows(&mut runtime, true);
    runtime
}

fn hide(runtime: &mut Runtime<App>, pages: &[Page]) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for page in pages {
            main.hide_entry(*page, true);
        }
    });
    settle(runtime);
}

fn says(runtime: &Runtime<App>, on: usize, of: usize) -> bool {
    let words = format!("Navigation entries: {on} of {of} on");
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.accessible_name.as_deref() == Some(&*words))
}

/// The buttons of the row, by their keys.
fn buttons(runtime: &Runtime<App>) -> Vec<&'static str> {
    let keys = ENTRIES.iter().map(|(_, button, _)| *button);
    keys.filter(|key| runtime.find(key).is_some()).collect()
}

#[test]
fn each_entry_is_hidden_and_shown_from_the_menu() {
    let mut runtime = general();
    assert!(says(&runtime, 4, 4));
    assert!(runtime.find(RESET).is_none());
    click(&mut runtime, TRIGGER);
    for (page, button, line) in ENTRIES {
        assert!(runtime.find(button).is_some(), "{button}");
        // The menu stays for the next choice.
        runtime.click(line);
        settle(&mut runtime);
        assert!(main_of(&runtime).hides_entry(page), "{button}");
        assert!(runtime.find(button).is_none(), "{button}");
        assert_eq!(buttons(&runtime).len(), 3, "{button}");
        assert!(says(&runtime, 3, 4), "{button}");
        runtime.click(line);
        settle(&mut runtime);
        assert!(runtime.find(button).is_some(), "{button}");
        assert!(says(&runtime, 4, 4), "{button}");
    }
    assert_eq!(main_of(&runtime).device().kept(HIDDEN), None);
    // With all of them hidden the settings are still there.
    for (_, _, line) in ENTRIES {
        runtime.click(line);
        settle(&mut runtime);
    }
    assert!(buttons(&runtime).is_empty());
    assert!(says(&runtime, 0, 4));
    assert!(runtime.find("open-settings").is_some());
}

#[test]
fn the_arrow_shows_all_again_and_so_does_restoring_the_defaults() {
    let mut runtime = general();
    let listed = |runtime: &Runtime<App>| {
        let lines = runtime.state.restore_lines(main_of(runtime));
        lines
            .iter()
            .any(|(label, _)| *label == "Navigation entries")
    };
    assert!(!listed(&runtime));
    hide(&mut runtime, &[Page::Issues, Page::Usage]);
    assert_eq!(buttons(&runtime), ["open-pulls", "open-workflows"]);
    assert!(listed(&runtime));
    click(&mut runtime, RESET);
    assert_eq!(buttons(&runtime).len(), 4);
    assert!(runtime.find(RESET).is_none());
    assert!(!listed(&runtime));

    hide(&mut runtime, &[Page::Issues]);
    runtime.update(|app, _| {
        app.ask_to_restore();
        app.restore_defaults();
    });
    settle(&mut runtime);
    assert_eq!(buttons(&runtime).len(), 4);
}

#[test]
fn workflows_count_only_where_the_server_has_them() {
    let mut runtime = general();
    hide(&mut runtime, &[Page::Workflows]);
    assert!(says(&runtime, 3, 4));
    workflows(&mut runtime, false);
    assert!(says(&runtime, 3, 3));
    // Nothing of this server is hidden.
    assert!(runtime.find(RESET).is_none());
    click(&mut runtime, TRIGGER);
    assert!(runtime.find("navigation-entry:Usage").is_some());
    assert!(runtime.find("navigation-entry:Workflows").is_none());
    // It is still hidden when they are on again.
    workflows(&mut runtime, true);
    assert!(says(&runtime, 3, 4));
    assert!(runtime.find("open-workflows").is_none());
}

#[test]
fn what_is_hidden_is_so_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let start = || {
        let mut runtime = scene("tools");
        let main = runtime.state.main_mut().expect("the main screen");
        main.load_preferences(Store::new(folder.path()));
        settle(&mut runtime);
        runtime
    };
    let mut runtime = start();
    assert_eq!(buttons(&runtime).len(), 3);
    hide(&mut runtime, &[Page::Pulls, Page::Usage]);
    assert_eq!(buttons(&runtime), ["open-issues"]);
    drop(runtime);
    assert_eq!(buttons(&start()), ["open-issues"]);
}

#[test]
fn a_hidden_page_opens_by_its_other_ways_and_leads_back() {
    let all = ENTRIES.map(|(page, ..)| page);
    for (title, page) in [
        ("Open pull requests", Page::Pulls),
        ("Open issues", Page::Issues),
        ("Open workflows", Page::Workflows),
        ("Open usage", Page::Usage),
    ] {
        let mut runtime = scene("tools");
        workflows(&mut runtime, true);
        hide(&mut runtime, &all);
        crate::palette_rest::open_and_pick(&mut runtime, title);
        assert_eq!(main_of(&runtime).page(), Some(page), "{title}");
        if page == Page::Usage {
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
        } else {
            press(&mut runtime, "page-back");
        }
        assert_eq!(main_of(&runtime).page(), None, "{title}");
        assert_eq!(main_of(&runtime).thread_id(), Some("t1"), "{title}");
        let elements = runtime.elements();
        let focused = { elements.iter() }.find(|one| one.focused);
        assert!(
            focused.is_some_and(|one| one.path.contains("/message")),
            "{title}"
        );
        assert!(buttons(&runtime).is_empty(), "{title}");
    }

    // The key of the usage, and a new tab.
    let mut runtime = scene("tools");
    hide(&mut runtime, &all);
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.run_command("usage.open", NOW, tx));
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));
    let mut runtime = scene("tools");
    hide(&mut runtime, &all);
    runtime.update(|app, _| app.main_mut().expect("the main screen").new_tab());
    settle(&mut runtime);
    press(&mut runtime, "start-page:Issues");
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
}

#[test]
fn the_search_leads_to_the_row() {
    let mut runtime = scene("settings-home");
    runtime.click("settings-search");
    for letter in "navigation entries".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    // The row itself is there, and its menu opens where it stands.
    assert_eq!(main_of(&runtime).settings_page(), Some(Settings::Home));
    click(&mut runtime, TRIGGER);
    runtime.click("navigation-entry:Usage");
    settle(&mut runtime);
    assert!(runtime.find("open-usage").is_none());
}

/// In the narrowest list what is left stands from the left in one row, none over another.
#[test]
fn the_row_has_room_in_the_narrowest_list() {
    let all = ENTRIES.map(|(page, ..)| page);
    for hidden in [&all[..0], &all[..1], &all[..]] {
        let mut runtime = scene("tools");
        workflows(&mut runtime, true);
        hide(&mut runtime, hidden);
        crate::tidy::drag_edge(&mut runtime, -100.0);
        let elements = runtime.elements();
        let rect = |key: &str| {
            let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
            found.unwrap_or_else(|| panic!("no {key}")).rect
        };
        let [left, _, wide, _] = rect("sidebar");
        assert!((wide - 208.0).abs() < 0.5, "{wide}");
        let shown = buttons(&runtime);
        assert_eq!(shown.len(), all.len() - hidden.len());
        let mut end = left;
        for key in ["open-settings"].into_iter().chain(shown) {
            let [x, _, w, h] = rect(key);
            assert!(x >= end, "{key} at {x}, after {end}");
            assert_eq!((w, h), (32.0, 32.0), "{key}");
            end = x + w;
        }
        assert!(end <= left + wide, "{end}");
    }
}
