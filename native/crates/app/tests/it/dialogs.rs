//! The system's file dialogs, answered as a person would: something chosen, several things, nothing,
//! and a computer that cannot show one.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{FileDialogKind, FileDialogOptions, Runtime};
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::project_setup::IMAGE_EXTENSIONS;
use talia_native_client::themes;
use talia_native_client::themes::open_vsx::Extension;

use crate::appearance::click;
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

const WHY: &str = "no portal answers";

fn asked(runtime: &Runtime<App>) -> (FileDialogKind, bool, FileDialogOptions) {
    let (kind, options) = runtime.file_dialog().expect("a dialog");
    (kind, runtime.file_dialog_multiple(), options.clone())
}

fn choose(runtime: &mut Runtime<App>, paths: &[PathBuf]) {
    runtime
        .resolve_file_dialog_files(Some(paths.to_vec()))
        .expect("a dialog");
    settle(runtime);
}

fn choose_one(runtime: &mut Runtime<App>, path: &Path) {
    runtime
        .resolve_file_dialog(Some(path.to_path_buf()))
        .expect("a dialog");
    settle(runtime);
}

fn told(runtime: &Runtime<App>) -> Vec<(String, Option<String>)> {
    { main_of(runtime).notices_said().into_iter() }
        .map(|(_, title, text)| (title, text))
        .collect()
}

/// `open` asks for the dialog. Left without a choice nothing is told; not shown, it is told why.
fn cancelled_and_refused(runtime: &mut Runtime<App>, open: &dyn Fn(&mut Runtime<App>)) {
    let before = told(runtime);
    open(runtime);
    runtime.resolve_file_dialog(None).expect("a dialog");
    settle(runtime);
    assert!(runtime.file_dialog().is_none());
    assert_eq!(told(runtime), before, "cancelled");

    open(runtime);
    assert!(runtime.file_dialog().is_some());
    runtime.refuse_file_dialog(WHY);
    settle(runtime);
    let after = told(runtime);
    let words = (
        "Unable to open the file dialog".to_owned(),
        Some(WHY.to_owned()),
    );
    assert!(after.contains(&words), "refused: {after:?}");
}

fn files(folder: &Path, names: &[&str]) -> Vec<PathBuf> {
    { names.iter() }
        .map(|name| {
            let path = folder.join(name);
            std::fs::write(&path, "x").expect("a file");
            path
        })
        .collect()
}

/// The dialog for a message's files.
pub(crate) fn attach(runtime: &mut Runtime<App>) {
    let pane = main_of(runtime).pane();
    let menu = format!("attach-{pane:?}-trigger");
    if runtime.find(&menu).is_some() {
        runtime.click(&menu);
        settle(runtime);
        runtime.click("attach-files");
    } else {
        runtime.click("attach");
    }
    settle(runtime);
}

#[test]
fn a_messages_files_come_from_the_dialog() {
    let folder = tempfile::tempdir().expect("a folder");
    let chosen = files(folder.path(), &["one.txt", "two.txt"]);
    let mut runtime = scene("light");
    let open = attach;
    cancelled_and_refused(&mut runtime, &open);
    assert!(main_of(&runtime).files().is_empty());
    open(&mut runtime);
    let (kind, several, options) = asked(&runtime);
    assert_eq!((kind, several), (FileDialogKind::Open, true));
    assert!(options.filters.is_empty(), "any kind of file");
    choose(&mut runtime, &chosen);
    let names: Vec<&str> = { main_of(&runtime).files().iter() }
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(names, ["one.txt", "two.txt"]);
}

#[test]
fn a_side_chats_files_come_from_the_dialog() {
    let folder = tempfile::tempdir().expect("a folder");
    let chosen = files(folder.path(), &["one.txt"]);
    let mut runtime = scene("side-pictures");
    let open = |runtime: &mut Runtime<App>| {
        runtime.click("side-attach");
        settle(runtime);
    };
    cancelled_and_refused(&mut runtime, &open);
    open(&mut runtime);
    let (kind, several, _) = asked(&runtime);
    assert_eq!((kind, several), (FileDialogKind::Open, true));
    choose(&mut runtime, &chosen);
    let main = main_of(&runtime);
    assert!(main.files().is_empty(), "not the thread's own message");
    assert_eq!(main.files_for("aside").len(), 1);
}

/// "Save image" of a right press on the opened picture.
fn save(runtime: &mut Runtime<App>) {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.key.as_deref() == Some("viewer-area"));
    let [x, y, wide, high] = found.expect("the picture").rect;
    let (x, y) = (x + wide / 2.0, y + high / 2.0);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(runtime);
    // The menu is the app's own: it stands over the viewer and takes the press.
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.text.as_deref() == Some("Save image"));
    let [x, y, wide, high] = found.expect("the entry").rect;
    let (x, y) = (x + wide / 2.0, y + high / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
    let main = main_of(runtime);
    assert!(main.small_menu().is_none() && main.viewer().is_some());
}

#[test]
fn a_picture_is_saved_where_the_dialog_says() {
    let mut runtime = scene("viewer");
    let open = |runtime: &mut Runtime<App>| {
        save(runtime);
    };
    let folder = tempfile::tempdir().expect("a folder");
    open(&mut runtime);
    let (kind, _, options) = asked(&runtime);
    assert_eq!(kind, FileDialogKind::Save);
    assert_eq!(options.file_name.as_deref(), Some("curves.png"));
    choose_one(&mut runtime, &folder.path().join("mine.png"));
    let saved = { actions(&runtime).iter() }.find_map(|action| match action {
        // In place of a file of that name: the dialog has asked.
        Action::Save {
            folder, name, over, ..
        } => Some((folder.clone(), name.clone(), *over)),
        _ => None,
    });
    assert_eq!(
        saved,
        Some((folder.path().to_path_buf(), "mine.png".to_owned(), true))
    );
    cancelled_and_refused(&mut runtime, &open);
}

/// The dialog can stand open for long, and the window goes on under it.
#[test]
fn a_picture_is_saved_though_its_thread_is_left_meanwhile() {
    let mut runtime = scene("viewer");
    save(&mut runtime);
    let folder = tempfile::tempdir().expect("a folder");
    let before = main_of(&runtime).thread_id().map(str::to_owned);
    let main = runtime.state.main_mut().expect("the main screen");
    main.new_thread();
    settle(&mut runtime);
    assert_ne!(main_of(&runtime).thread_id().map(str::to_owned), before);
    choose_one(&mut runtime, &folder.path().join("mine.png"));
    let saved = |action: &Action| matches!(action, Action::Save { name, .. } if name == "mine.png");
    assert!(actions(&runtime).iter().any(saved));
}

#[test]
fn a_projects_icon_is_one_picture_of_its_folder() {
    let data = tempfile::tempdir().expect("a folder");
    let mut runtime = crate::project_setup::page_of_p1();
    crate::tidy::keeps_data_in(&mut runtime, data.path());
    runtime.click("upload-icon");
    settle(&mut runtime);
    let open = |runtime: &mut Runtime<App>| {
        runtime.click("icon-files-external");
        settle(runtime);
    };
    cancelled_and_refused(&mut runtime, &open);
    open(&mut runtime);
    let (kind, several, options) = asked(&runtime);
    assert_eq!((kind, several), (FileDialogKind::Open, false));
    assert!(options.directory.is_some(), "it starts in the project");
    let kinds = IMAGE_EXTENSIONS.iter().map(|one| (*one).to_owned());
    assert_eq!(
        options.filters,
        [("Images".to_owned(), kinds.collect::<Vec<_>>())]
    );
    let picture = options.directory.expect("a folder").join("mark.png");
    choose_one(&mut runtime, &picture);
    assert!(runtime.find("icon-files-external").is_none(), "it is taken");
}

fn refused_theme(runtime: &Runtime<App>) -> Option<String> {
    let adding = main_of(runtime).theme_imports().adding.as_ref();
    adding.and_then(|adding| adding.error.clone())
}

#[test]
fn themes_come_from_the_dialog_and_go_out_through_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let theme = |name: &str| {
        let path = folder.path().join(format!("{name}.json"));
        let words = format!(
            r##"{{"version":1,"name":"{name}","appearance":"light","colors":{{"canvas":"#fafafa"}}}}"##
        );
        std::fs::write(&path, words).expect("a file");
        path
    };
    let (sea, moss, clay) = (theme("Sea"), theme("Moss"), theme("Clay"));
    let other = folder.path().join("list.json");
    std::fs::write(&other, r#"{"shopping":["bread"]}"#).expect("a file");
    let words = folder.path().join("words.json");
    std::fs::write(&words, "not JSON").expect("a file");
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = crate::scene_with(
        home.path().to_path_buf(),
        "appearance",
        talia_native::SIZE,
        || talia_native::scenes::NOW,
    );
    click(&mut runtime, "theme-bring");
    let open = |runtime: &mut Runtime<App>| {
        runtime.click("theme-import");
        settle(runtime);
    };
    cancelled_and_refused(&mut runtime, &open);
    open(&mut runtime);
    let (kind, several, options) = asked(&runtime);
    assert_eq!((kind, several), (FileDialogKind::Open, true));
    assert_eq!(
        options.filters,
        [("JSON".to_owned(), vec!["json".to_owned()])]
    );

    // What is no theme is told at once, not first when it is to be added.
    choose(&mut runtime, &[other]);
    assert!(refused_theme(&runtime).is_some());
    assert!(runtime.find("theme-refused").is_some());
    open(&mut runtime);
    choose(&mut runtime, &[words]);
    assert!(refused_theme(&runtime).is_some());
    open(&mut runtime);
    choose(&mut runtime, &[folder.path().join("gone.json")]);
    let unread = refused_theme(&runtime).expect("words");
    assert!(unread.contains("Could not read"), "{unread}");

    // One is shown first, several are added.
    open(&mut runtime);
    choose(&mut runtime, &[sea]);
    assert_eq!(refused_theme(&runtime), None);
    runtime.click("theme-add");
    settle(&mut runtime);
    click(&mut runtime, "theme-bring");
    open(&mut runtime);
    choose(&mut runtime, &[moss, clay]);
    let installed = themes::installed(main_of(&runtime).device());
    let mut names: Vec<&str> = installed.iter().map(|one| &*one.label).collect();
    names.sort_unstable();
    assert_eq!(names, ["Clay", "Moss", "Sea"]);

    let open = |runtime: &mut Runtime<App>| click(runtime, "theme-export-sea");
    cancelled_and_refused(&mut runtime, &open);
    open(&mut runtime);
    assert_eq!(asked(&runtime).0, FileDialogKind::Save);
    let out = folder.path().join("out.json");
    choose_one(&mut runtime, &out);
    let written = std::fs::read_to_string(&out).expect("the file");
    let read = themes::parse_import(&written).expect("a theme");
    assert_eq!(read.label, "Sea");
}

#[test]
fn a_page_of_the_browser_is_told_nothing_when_no_dialog_opens() {
    let mut runtime = scene("browser-files");
    let open = |runtime: &mut Runtime<App>| {
        runtime.click("browser-files:choose");
        settle(runtime);
    };
    cancelled_and_refused(&mut runtime, &open);
    assert!(
        runtime.find("browser-files:choose").is_some(),
        "it is still asked"
    );
}

fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let all = runtime.elements();
    let found = { all.iter() }.find(|one| !one.exiting && one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

/// What does not fit scrolls inside the dialog. On a real Mac the themes that were found ran over
/// its edge.
#[test]
fn the_themes_that_are_found_stay_inside_the_dialog() {
    let mut runtime = scene_in("appearance", (1000.0, 700.0), || scenes::NOW);
    click(&mut runtime, "theme-bring");
    runtime.state.open_theme_search();
    let found = { 0..30 }
        .map(|one| Extension::made_up("keeper", &format!("Harbour {one}"), "", 12.0))
        .collect();
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_theme_results("harbour", found);
    settle(&mut runtime);
    let (card, body) = (
        rect(&runtime, "add-theme"),
        rect(&runtime, "add-theme-body"),
    );
    assert!(card[1] + card[3] <= 700.0, "{card:?}");
    assert!(body[1] + body[3] <= card[1] + card[3], "{card:?} {body:?}");
    let list = rect(&runtime, "theme-results");
    assert!(list[3] > body[3], "nothing to scroll: {list:?}");
}

/// The chosen icon's path is one long word, which ran under the buttons beside it.
#[test]
fn a_long_path_of_an_icon_takes_several_lines() {
    let mut runtime = crate::project_setup::page_of_p1();
    let path = format!("{}.png", "a".repeat(300));
    let view = runtime.state.main_mut().expect("the main screen");
    let shell = Arc::make_mut(&mut view.view.shell);
    for project in &mut shell.projects {
        Arc::make_mut(project).favicon_path = Some(path.clone());
    }
    settle(&mut runtime);
    let all = runtime.elements();
    let words = all.iter().find(|one| one.text.as_deref() == Some(&*path));
    let words = words.expect("the path").rect;
    assert!(words[3] > 40.0, "{words:?}");
}
