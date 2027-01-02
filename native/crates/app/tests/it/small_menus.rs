//! The menus of a right press on what had none: pictures and videos of a message, pull requests,
//! a branch's name, a subagent's row, the microphone while it works, a workflow file's title and
//! a thread that the search found.

use rune::{Runtime, clipboard};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::viewer_scenes::serve;
use talia_native::workflows_scenes::files;
use talia_native_client::Action;

use crate::starts::{ALL_RIGHTS, permits};
use crate::threads::choose;
use crate::window::{actions, main_of};
use crate::{dictation, find, scene, settle, workflows};

/// Right presses the first element with `key` anywhere in its path.
pub(crate) fn right(runtime: &mut Runtime<App>, key: &str) {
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

/// The path of the picture that is called so, once it is decoded.
fn pictured(runtime: &mut Runtime<App>, label: &str) -> String {
    let start = std::time::Instant::now();
    loop {
        let mut all = runtime.elements().into_iter();
        if let Some(found) = all.find(|one| one.label.as_deref() == Some(label)) {
            return found.path;
        }
        assert!(start.elapsed().as_secs() < 20, "no {label}");
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(runtime);
    }
}

pub(crate) fn entries(runtime: &Runtime<App>) -> Vec<String> {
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
    let curves = pictured(&mut runtime, "Preview The two curves");
    right(&mut runtime, &curves);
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
    let curves = pictured(&mut runtime, "Preview The two curves");
    right(&mut runtime, &curves);
    take(&mut runtime, "Save image");
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert!(actions(&runtime).iter().any(|action| matches!(
        action,
        Action::Save { name, over: false, .. } if name == "curves.png"
    )));
}

/// Drawn by the app, over the viewer: a native one is there on a Mac and on Windows only.
#[test]
fn the_picture_in_the_viewer_has_its_menu_there() {
    let mut runtime = scene("viewer");
    // The same picture is in the answer under it.
    crate::viewer::opened(&mut runtime, (640, 360));
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    right(&mut runtime, "viewer-area");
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
    assert!(main_of(&runtime).viewer().is_some());
    // Escape closes the menu first.
    right(&mut runtime, "viewer-area");
    runtime.key(rune::Key::Escape.into());
    settle(&mut runtime);
    assert!(main_of(&runtime).small_menu().is_none());
    assert!(main_of(&runtime).viewer().is_some());
    right(&mut runtime, "viewer-area");
    take(&mut runtime, "Open in file viewer");
    assert!(main_of(&runtime).viewer().is_none());
    assert!(matches!(
        main_of(&runtime).surface(),
        Some(Surface::File(path)) if path == "charts/curves.png"
    ));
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
    let second = pictured(&mut runtime, "Preview screenshot image 2");
    right(&mut runtime, &second);
    assert_eq!(entries(&runtime), ["Save image", "Copy image"]);
    take(&mut runtime, "Copy image");

    let mut runtime = scene("viewed-strip");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let curves = pictured(&mut runtime, "Preview curves.png");
    right(&mut runtime, &curves);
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
    assert_eq!(runtime.take_url_requests(), [copied.as_str()]);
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

#[test]
fn a_branchs_name_is_copied_from_its_row_and_from_the_list() {
    let mut runtime = scene("tools");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    right(&mut runtime, "branch");
    assert_eq!(entries(&runtime), ["Copy branch name"]);
    take(&mut runtime, "Copy branch name");
    let branch = main_of(&runtime)
        .thread_row()
        .and_then(|row| row.branch.clone())
        .expect("the thread's branch");
    assert_eq!(board.text().as_deref().map(String::as_str), Some(&*branch));

    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &ALL_RIGHTS);
    right(&mut runtime, "branch:main");
    assert_eq!(entries(&runtime), ["Copy branch name"]);
    take(&mut runtime, "Copy branch name");
    assert_eq!(board.text().as_deref().map(String::as_str), Some("main"));
    // Nothing was switched by it.
    assert!(crate::threads::asked(&runtime, "vcs.switchRef").is_none());
}

#[test]
fn a_subagents_row_opens_it_beside_or_in_the_threads_place() {
    let mut runtime = scene("subagent-panel");
    let row = "subagent-open:thread:oil-thread";
    right(&mut runtime, row);
    assert_eq!(
        entries(&runtime),
        ["Open in side panel", "Open in main view"]
    );
    take(&mut runtime, "Open in side panel");
    assert!(matches!(
        main_of(&runtime).surface(),
        Some(Surface::Side(thread)) if thread == "oil-thread"
    ));

    let mut runtime = scene("subagent-panel");
    right(&mut runtime, row);
    take(&mut runtime, "Open in main view");
    assert_eq!(main_of(&runtime).thread_id(), Some("oil-thread"));
}

#[test]
fn the_microphone_finishes_or_gives_up_while_it_records() {
    let (mut runtime, _mic) = dictation::ready();
    // At rest there is nothing to finish or give up.
    right(&mut runtime, "dictate");
    assert!(main_of(&runtime).small_menu().is_none());
    dictation::click(&mut runtime, "dictate");
    right(&mut runtime, "dictate");
    assert_eq!(
        entries(&runtime),
        ["Stop voice input", "Cancel voice input"]
    );
    take(&mut runtime, "Cancel voice input");
    assert!(main_of(&runtime).dictating().is_none());

    // The microphone of a comment, whose popover stays.
    let (mut runtime, _mic) = dictation::commenting();
    dictation::click(&mut runtime, "comment-dictate");
    right(&mut runtime, "comment-dictate");
    assert_eq!(
        entries(&runtime),
        ["Stop voice input", "Cancel voice input"]
    );
    take(&mut runtime, "Cancel voice input");
    assert!(main_of(&runtime).dictating_comment().is_none());
    assert!(runtime.find("comment-dictate").is_some());
}

#[test]
fn a_workflow_files_title_copies_its_path() {
    let mut runtime = scene("workflows");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.click("workflows-definitions");
    settle(&mut runtime);
    let (number, _) = workflows::calls(&runtime, "workflows.getDefinition")
        .pop()
        .expect("read");
    workflows::answered(&mut runtime, number, files());
    runtime.click("definition-ship.ts");
    settle(&mut runtime);
    right(&mut runtime, "definition-title");
    let words = entries(&runtime);
    assert_eq!(words.first().map(String::as_str), Some("Copy path"));
    take(&mut runtime, "Copy path");
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("/harbor/workflows/ship.ts")
    );
}

#[test]
fn a_thread_the_search_found_has_the_threads_menu_without_rename() {
    let mut runtime = find::searching("lamp");
    let found = (runtime.elements().into_iter())
        .find(|one| one.path.contains("found:"))
        .expect("a result")
        .path;
    right(&mut runtime, &found);
    let said: Vec<String> = (runtime.elements().into_iter())
        .filter_map(|one| one.accessible_name)
        .collect();
    assert!(said.iter().any(|words| words == "Mark unread"), "{said:?}");
    assert!(!said.iter().any(|words| words.starts_with("Rename")));
}

#[test]
fn archive_in_the_menu_of_a_found_thread_archives_that_one_and_not_the_open_one() {
    let mut runtime = find::searching("lamp");
    let open = main_of(&runtime)
        .thread_id()
        .expect("an open thread")
        .to_owned();
    let (found, id) = (runtime.elements().into_iter())
        .filter_map(|one| {
            let (_, id) = one.path.split_once("found:")?;
            Some((one.path.clone(), id.to_owned()))
        })
        .find(|(_, id)| *id != open && !id.contains('/'))
        .expect("a result that is not open");
    right(&mut runtime, &found);
    choose(&mut runtime, "Archive");
    let command = (actions(&runtime).iter().rev())
        .find_map(|action| match action {
            Action::Call { call, .. } if call.payload["type"] == "thread.archive" => {
                Some(call.payload.clone())
            }
            _ => None,
        })
        .expect("an archive command");
    assert_eq!(command["threadId"], id.as_str());
    assert_eq!(main_of(&runtime).thread_id(), Some(open.as_str()));
}
