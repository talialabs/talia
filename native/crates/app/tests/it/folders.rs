//! The list by project folders: the setting, what folds, the order made by hand, and what the
//! keys count.

use std::path::Path;

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native_client::Store;

use crate::keyboard::letter;
use crate::threads::{choose, row_of};
use crate::window::{main_of, toast, toasted};
use crate::{FRAME, enter, scene, settle};

/// The scene without folders, with what this device chooses kept in `folder`.
fn kept(folder: &Path) -> Runtime<App> {
    let mut runtime = scene("folders-off");
    let store = Store::new(folder);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.load_preferences(store.clone());
        main.load_tidy(store, Default::default());
    });
    settle(&mut runtime);
    runtime
}

/// The same, with the folders on.
pub(crate) fn folders(folder: &Path) -> Runtime<App> {
    let mut runtime = kept(folder);
    keep(&mut runtime, "boringSidebarEnabled", true.into());
    runtime
}

fn keep(runtime: &mut Runtime<App>, key: &'static str, value: serde_json::Value) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference(key, value);
    });
    settle(runtime);
}

/// The folders' headers, from the top: what each says, where it is, and whether it is open.
fn headers(runtime: &Runtime<App>) -> Vec<(String, [f32; 4], String)> {
    let elements = runtime.elements().into_iter();
    let mut found: Vec<(String, [f32; 4], String)> = elements
        .filter(|one| one.key.as_deref() == Some("folder"))
        .map(|one| {
            let name = one.accessible_name.unwrap_or_default().to_string();
            (name, one.rect, one.path.to_string())
        })
        .collect();
    found.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    found
}

fn names(runtime: &Runtime<App>) -> Vec<String> {
    headers(runtime).into_iter().map(|one| one.0).collect()
}

fn header(runtime: &Runtime<App>, name: &str) -> ([f32; 4], String) {
    let found = headers(runtime).into_iter().find(|one| one.0 == name);
    let (_, rect, path) =
        found.unwrap_or_else(|| panic!("no folder {name} in {:?}", names(runtime)));
    (rect, path)
}

fn press_folder(runtime: &mut Runtime<App>, name: &str) {
    let (_, path) = header(runtime, name);
    runtime.click(&path);
    settle(runtime);
}

/// The threads of the list, from the top.
fn rows(runtime: &Runtime<App>) -> Vec<String> {
    let mut found: Vec<(f32, String)> = (runtime.elements().iter())
        .filter_map(|one| {
            let thread = one.path.strip_suffix("/card")?;
            let thread = thread.rsplit('/').next()?;
            Some((one.rect[1], thread.to_owned()))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|one| one.1).collect()
}

/// Takes a folder's header onto another's and, unless `then` says otherwise, lets go.
fn drag(runtime: &mut Runtime<App>, from: &str, onto: &str, then: Option<Key>) {
    let [x, y, _, h] = header(runtime, from).0;
    let [_, to, _, high] = header(runtime, onto).0;
    let (x, y, to) = (x + 40.0, y + h / 2.0, to + high / 2.0);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_move(x, (y + to) / 2.0);
    runtime.frame(FRAME);
    runtime.pointer_move(x, to);
    settle(runtime);
    if let Some(key) = then {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    }
    runtime.pointer_up(x, to);
    runtime.frame(FRAME);
    // What was let go is there at once, as faint as it was while it was dragged.
    let folders =
        { runtime.elements().into_iter() }.filter(|one| one.key.as_deref() == Some("folder"));
    for one in folders {
        assert!(one.opacity > 0.45, "{one:?}");
    }
    let landed = headers(runtime);
    settle(runtime);
    assert_eq!(headers(runtime), landed);
}

const BY_SERVER: [&str; 4] = ["Tide gauge", "Lighthouse", "Harbour", "Buoys"];

#[test]
fn the_setting_changes_the_list_at_once_and_is_there_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept(folder.path());
    assert!(names(&runtime).is_empty());
    let flat = rows(&runtime);

    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Labs));
    settle(&mut runtime);
    runtime.click("labs-accept");
    settle(&mut runtime);
    // The second switch is there only with the first on.
    assert!(runtime.find("set-boring-sidebar-multiline").is_none());
    runtime.update(|_, tx| tx.scroll_center("set-boring-sidebar".to_owned()));
    settle(&mut runtime);
    runtime.click("set-boring-sidebar");
    settle(&mut runtime);
    assert!(runtime.find("set-boring-sidebar-multiline").is_some());
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    assert_eq!(names(&runtime), BY_SERVER);
    assert_ne!(rows(&runtime), flat);

    let again = kept(folder.path());
    assert_eq!(names(&again), BY_SERVER);
}

#[test]
fn the_palette_turns_the_folders_on_and_off_on_a_device_that_knows_labs() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept(folder.path());
    let offered = |runtime: &mut Runtime<App>| {
        letter(runtime, 'k');
        for one in "boring".chars() {
            runtime.key(KeyEvent::from(Key::Text(one.to_string())));
        }
        settle(runtime);
        runtime.elements().into_iter().find_map(|one| {
            let name = one.accessible_name?.to_string();
            name.ends_with("boring sidebar").then_some(name)
        })
    };
    assert_eq!(offered(&mut runtime), None);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);

    keep(&mut runtime, "labsWarningAccepted", true.into());
    assert_eq!(
        offered(&mut runtime).as_deref(),
        Some("Turn on boring sidebar")
    );
    enter(&mut runtime, "");
    settle(&mut runtime);
    assert_eq!(names(&runtime), BY_SERVER);
    assert_eq!(
        offered(&mut runtime).as_deref(),
        Some("Turn off boring sidebar")
    );
    enter(&mut runtime, "");
    settle(&mut runtime);
    assert!(names(&runtime).is_empty());
}

#[test]
fn a_folder_folds_by_a_press_and_by_the_arrows_and_stays_folded() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    let all = rows(&runtime);
    assert!(all.contains(&"t3".to_owned()) && all.contains(&"h2".to_owned()));
    assert!(!all.contains(&"t8".to_owned()), "more than six: {all:?}");
    runtime.click("folder-more");
    settle(&mut runtime);
    assert!(rows(&runtime).contains(&"t8".to_owned()));
    runtime.click("folder-more");
    settle(&mut runtime);
    assert_eq!(rows(&runtime), all);

    // The open thread stays listed in its closed folder.
    press_folder(&mut runtime, "Lighthouse");
    let closed = rows(&runtime);
    assert!(closed.contains(&"t2".to_owned()) && !closed.contains(&"t3".to_owned()));

    // The next start opens the thread, and its folder stays closed. A thread in another folder is
    // shown there, and the closed one has no row left.
    let mut again = folders(folder.path());
    assert_eq!(rows(&again), closed);
    again.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("h1");
    });
    settle(&mut again);
    let kept = rows(&again);
    assert!(kept.contains(&"h1".to_owned()), "{kept:?}");
    assert!(!kept.iter().any(|id| id == "t2" || id == "t3"), "{kept:?}");

    // The header that was pressed has the keyboard.
    runtime.key(KeyEvent::from(Key::Right));
    settle(&mut runtime);
    assert_eq!(rows(&runtime), all);
    runtime.key(KeyEvent::from(Key::Right));
    settle(&mut runtime);
    assert_eq!(rows(&runtime), all);
    runtime.key(KeyEvent::from(Key::Left));
    settle(&mut runtime);
    assert_eq!(rows(&runtime), closed);
}

#[test]
fn a_folder_made_to_wait_says_so_when_it_is_closed() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    press_folder(&mut runtime, "Harbour");
    assert!(
        names(&runtime).contains(&"Harbour, needs you".to_owned()),
        "{:?}",
        names(&runtime)
    );
}

#[test]
fn folders_are_put_in_order_by_hand_and_stay_so() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    keep(&mut runtime, "sidebarProjectSortOrder", "manual".into());
    assert_eq!(names(&runtime), BY_SERVER);

    // Let go of with Escape, nothing moves.
    drag(&mut runtime, "Harbour", "Lighthouse", Some(Key::Escape));
    assert_eq!(names(&runtime), BY_SERVER);
    // Nor past the pinned ones.
    drag(&mut runtime, "Harbour", "Tide gauge", None);
    assert_eq!(names(&runtime), BY_SERVER);

    drag(&mut runtime, "Harbour", "Lighthouse", None);
    let moved = ["Tide gauge", "Harbour", "Lighthouse", "Buoys"];
    assert_eq!(names(&runtime), moved);

    let mut again = folders(folder.path());
    keep(&mut again, "sidebarProjectSortOrder", "manual".into());
    assert_eq!(names(&again), moved);
}

#[test]
fn an_order_that_cannot_be_saved_is_put_back() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    keep(&mut runtime, "sidebarProjectSortOrder", "manual".into());
    // A folder where the file would be: it cannot be written.
    std::fs::create_dir(folder.path().join("project-folders.json")).expect("in the way");
    drag(&mut runtime, "Harbour", "Lighthouse", None);
    assert_eq!(names(&runtime), BY_SERVER);
    let said = toasted(&runtime).map(|one| one.0);
    assert_eq!(
        said,
        toast("The folders were not saved", "").map(|one| one.0)
    );
}

#[test]
fn folders_in_an_order_of_their_own_are_not_dragged() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    let before = names(&runtime);
    drag(&mut runtime, "Harbour", "Lighthouse", None);
    assert_eq!(names(&runtime), before);
}

#[test]
fn a_thread_let_go_on_another_folder_is_asked_to_move_there() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    let listed = rows(&runtime);
    let let_go = |runtime: &mut Runtime<App>, to: f32| {
        let [x, y, _, h] = row_of(runtime, "t3");
        runtime.pointer_down(x + 40.0, y + h / 2.0);
        runtime.frame(FRAME);
        runtime.pointer_move(x + 40.0, to);
        settle(runtime);
        runtime.pointer_up(x + 40.0, to);
        settle(runtime);
    };
    // On a row of the list nothing is put in order.
    let [_, y, _, h] = row_of(&runtime, "t5");
    let_go(&mut runtime, y + h / 2.0);
    assert_eq!(rows(&runtime), listed);
    assert!(runtime.find("move-dialog").is_none());

    let [_, y, _, h] = header(&runtime, "Harbour").0;
    let_go(&mut runtime, y + h / 2.0);
    assert!(runtime.find("move-dialog").is_some());
}

#[test]
fn the_project_filter_leaves_the_folders_of_what_is_picked() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    runtime.update(|app, _| {
        let now = app.now;
        let main = app.main_mut().expect("main");
        main.set_scope(vec!["p3".into(), "p2".into()], now);
    });
    settle(&mut runtime);
    assert_eq!(names(&runtime), ["Tide gauge", "Harbour"]);
    let listed = rows(&runtime);
    assert!(
        !listed.iter().any(|one| one.starts_with('t') && one != "t1"),
        "{listed:?}"
    );
}

#[test]
fn the_thread_keys_count_the_list_as_it_is_drawn() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    // The pinned one, then the folders from the top, without what is not drawn.
    press_folder(&mut runtime, "Lighthouse");
    let drawn = rows(&runtime);
    assert_eq!(drawn[..4], ["t1", "t2", "h1", "h2"]);
    // The open thread's row is in a closed folder only while it is open, so each is counted anew.
    for digit in ['3', '1', '4', '2'] {
        let drawn = rows(&runtime);
        let at = digit.to_digit(10).expect("a digit") as usize - 1;
        letter(&mut runtime, digit);
        assert_eq!(main_of(&runtime).thread_id(), Some(drawn[at].as_str()));
    }
    let step = |runtime: &mut Runtime<App>, back: bool| {
        let drawn = rows(runtime);
        let open = main_of(runtime).thread_id().expect("a thread").to_owned();
        let at = drawn.iter().position(|one| *one == open).expect("listed");
        let next = if back { at - 1 } else { at + 1 };
        let mods = Mods {
            ctrl: true,
            shift: back,
            ..Mods::default()
        };
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods,
        });
        settle(runtime);
        assert_eq!(main_of(runtime).thread_id(), Some(drawn[next].as_str()));
    };
    step(&mut runtime, false);
    step(&mut runtime, false);
    step(&mut runtime, true);
}

#[test]
fn a_folder_has_a_menu_and_a_button_for_a_new_thread() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    let [x, y, w, h] = header(&runtime, "Harbour").0;
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    choose(&mut runtime, "New thread");
    assert_eq!(draft_project(&runtime).as_deref(), Some("p2"));

    // The keyboard opens the same menu.
    press_folder(&mut runtime, "Lighthouse");
    runtime.key(KeyEvent::from(Key::ContextMenu));
    settle(&mut runtime);
    choose(&mut runtime, "New thread");
    assert_eq!(draft_project(&runtime).as_deref(), Some("p1"));
}

/// The project of the thread being written.
fn draft_project(runtime: &Runtime<App>) -> Option<String> {
    let draft = main_of(runtime).new_draft();
    draft.map(|draft| draft.row.project_id.clone())
}

#[test]
fn the_pickers_have_the_projects_in_the_order_made_by_hand() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = folders(folder.path());
    keep(&mut runtime, "sidebarProjectSortOrder", "manual".into());
    drag(&mut runtime, "Harbour", "Lighthouse", None);
    letter(&mut runtime, 'k');
    enter(&mut runtime, "new thread in...");
    settle(&mut runtime);
    let listed: Vec<String> = (runtime.elements().into_iter())
        .filter(|one| one.role == "option" || one.role == "menuitem")
        .filter_map(|one| Some(one.accessible_name?.to_string()))
        .collect();
    let at = |name: &str| {
        let found = listed.iter().position(|one| one.contains(name));
        found.unwrap_or_else(|| panic!("no {name} in {listed:?}"))
    };
    // The open thread's project leads; then as they were put.
    assert!(at("Lighthouse") < at("Harbour"), "{listed:?}");
}
