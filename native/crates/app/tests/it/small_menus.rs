//! The menus of a right press on what had none: pictures and videos of a message, and pull
//! requests.

use rune::{Runtime, clipboard};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::viewer_scenes::serve;
use talia_native_client::Action;

use crate::window::{actions, main_of};
use crate::{scene, settle};

/// Right presses the first element with `key` anywhere in its path.
fn right(runtime: &mut Runtime<App>, key: &str) {
    // A picture is decoded on a thread of its own, which in a scene wakes nothing.
    let start = std::time::Instant::now();
    let found = loop {
        if let Some(found) = runtime.find(key) {
            break found;
        }
        assert!(start.elapsed().as_secs() < 20, "no {key}");
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(runtime);
    };
    runtime.secondary_down(found.0, found.1);
    runtime.secondary_up(found.0, found.1);
    settle(runtime);
}

fn entries(runtime: &Runtime<App>) -> Vec<String> {
    main_of(runtime).small_menu_entries()
}

fn take(runtime: &mut Runtime<App>, words: &str) {
    runtime.click_by_role("menuitem", words);
    settle(runtime);
    assert!(main_of(runtime).small_menu().is_none());
}

#[test]
fn a_picture_of_an_answer_has_its_paths_and_is_saved() {
    let mut runtime = scene("answer-pictures");
    let folder = tempfile::tempdir().expect("a folder");
    runtime.state.downloads = Some(folder.path().to_owned());
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    right(&mut runtime, "picture");
    assert_eq!(
        entries(&runtime),
        [
            "Copy full path",
            "Copy relative path",
            "Open in file viewer",
            "Save image",
            "Copy image"
        ]
    );
    take(&mut runtime, "Copy relative path");
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("charts/curves.png")
    );
    right(&mut runtime, "picture");
    take(&mut runtime, "Save image");
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert!(actions(&runtime).iter().any(|action| matches!(
        action,
        Action::Save { name, .. } if name == "curves.png"
    )));
}

#[test]
fn a_video_of_an_answer_is_saved_or_opened_as_a_file() {
    let mut runtime = scene("answer-pictures");
    let folder = tempfile::tempdir().expect("a folder");
    runtime.state.downloads = Some(folder.path().to_owned());
    right(&mut runtime, "media-2");
    assert_eq!(
        entries(&runtime),
        [
            "Copy full path",
            "Copy relative path",
            "Open in file viewer",
            "Save video"
        ]
    );
    take(&mut runtime, "Open in file viewer");
    assert!(matches!(
        main_of(&runtime).surface(),
        Some(Surface::File(_))
    ));
}

#[test]
fn a_tools_picture_and_one_a_step_looked_at_have_theirs() {
    let mut runtime = scene("tool-pictures");
    let folder = tempfile::tempdir().expect("a folder");
    runtime.state.downloads = Some(folder.path().to_owned());
    right(&mut runtime, "tool-picture-1");
    assert_eq!(entries(&runtime), ["Save image", "Copy image"]);
    take(&mut runtime, "Copy image");

    let mut runtime = scene("viewed-strip");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    right(&mut runtime, "viewed-picture-1");
    assert_eq!(
        entries(&runtime),
        [
            "Copy full path",
            "Copy relative path",
            "Open in file viewer",
            "Copy image"
        ]
    );
    take(&mut runtime, "Copy relative path");
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("charts/curves.png")
    );
}

#[test]
fn a_pull_requests_number_copies_and_opens_its_link() {
    let mut runtime = scene("pulls");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let number = (runtime.elements().into_iter())
        .find(|one| one.path.contains("pull-number:"))
        .expect("a number")
        .path;
    right(&mut runtime, &number);
    assert_eq!(entries(&runtime), ["Copy link", "Open on GitHub"]);
    take(&mut runtime, "Copy link");
    let copied = board.text().expect("a link");
    assert!(copied.starts_with("https://"), "{:?}", *copied);
    right(&mut runtime, &number);
    take(&mut runtime, "Open on GitHub");
    assert_eq!(runtime.take_url_requests(), [copied.to_string()]);
}

#[test]
fn the_number_over_a_pull_requests_page_has_the_same_menu() {
    let mut runtime = scene("pull");
    right(&mut runtime, "pull-number");
    assert_eq!(entries(&runtime), ["Copy link", "Open on GitHub"]);
}

#[test]
fn a_right_press_on_a_linked_pull_request_opens_the_rows_menu() {
    let mut runtime = scene("linked-pulls");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let row = "linked-pull:github.com/harbour/lighthouse#51";
    right(&mut runtime, row);
    assert_eq!(
        main_of(&runtime).linked_menu(),
        Some("github.com/harbour/lighthouse#51")
    );
    runtime.click_by_role("menuitem", "Copy link");
    settle(&mut runtime);
    assert!(board.text().is_some_and(|link| link.ends_with("/pull/51")));
    assert!(main_of(&runtime).linked_menu().is_none());
}
