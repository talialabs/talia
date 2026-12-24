//! Files copied in a file manager and pasted into the message field are attached to the message, as
//! dropped ones are. The file manager puts their names beside them as text: those are not pasted.

use std::path::PathBuf;

use rune::{ClipboardContent, ClipboardImage, Runtime};
use talia_native::app::{App, Main};
use talia_native_client::Action;
use talia_native_testing::Home;

use crate::attached_words::words;
use crate::settings_chat::{hold_pictures, wait_for_pictures};
use crate::window::{actions, main_of};
use crate::{enter_text, scene, settle};

fn main_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

fn png() -> Vec<u8> {
    let picture = ClipboardImage::from_rgba(2, 2, &[90; 16]).expect("a picture");
    picture.png().to_vec()
}

/// Files of these names in a folder.
fn files(home: &Home, names: &[&str]) -> Vec<PathBuf> {
    let made = names.iter().map(|name| {
        let path = home.path().join(name);
        let bytes = match name.rsplit('.').next() {
            Some("jpg" | "jpeg") => vec![0xff, 0xd8, 0xff, 0xe0, 0, 16],
            Some("png") => png(),
            _ => b"some words".to_vec(),
        };
        std::fs::write(&path, bytes).expect("a file");
        path
    });
    made.collect()
}

/// What Finder puts on the clipboard for files that are copied: them, and their names as text.
fn copied(files: &[PathBuf], between: &str) -> ClipboardContent {
    let names: Vec<&str> = { files.iter() }
        .map(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .expect("a name")
        })
        .collect();
    ClipboardContent::new(names.join(between)).with_files(files.to_vec())
}

fn paste(runtime: &mut Runtime<App>, content: ClipboardContent) {
    // Read from a clipboard, as a real paste is.
    let board = rune::clipboard::memory();
    board.set_content(content);
    runtime.use_clipboard(&board);
    runtime.update(|_, tx| tx.request_paste());
    settle(runtime);
}

fn open_thread(runtime: &Runtime<App>) -> String {
    main_of(runtime).thread_id().expect("a thread").to_owned()
}

/// The names of the pictures, and of the other files, of a thread's message.
fn attached(runtime: &Runtime<App>, thread: &str) -> (Vec<String>, Vec<String>) {
    let main = main_of(runtime);
    let pictures = main.pictures_for(thread).iter();
    let files = main.files_for(thread).iter();
    (
        pictures.map(|one| one.name.clone()).collect(),
        files.map(|one| one.name.clone()).collect(),
    )
}

#[test]
fn copied_files_are_attached_in_their_order_and_their_names_are_not_pasted() {
    let nine = [
        "one.png",
        "two.png",
        "3.png",
        "Bildschirmfoto 4.png",
        "e.png",
        "a.png",
        "z.png",
        "8.png",
        "9.png",
    ];
    // The files; which of them are pictures and which are not; what is said of the rest.
    type Case<'a> = (&'a [&'a str], &'a [&'a str], &'a [&'a str], Option<&'a str>);
    let cases: [Case; 7] = [
        (&nine, &nine, &[], None),
        (&["one.png"], &["one.png"], &[], None),
        (&["photo.jpg"], &["photo.jpg"], &[], None),
        (&["notes.txt"], &[], &["notes.txt"], None),
        (
            &["b.pdf", "one.png", "a.txt", "photo.jpeg"],
            &["one.png", "photo.jpeg"],
            &["b.pdf", "a.txt"],
            None,
        ),
        (
            &["photo.heic", "one.png"],
            &["one.png"],
            &[],
            Some(
                "'photo.heic' is not a supported image type. Attach GIF, JPEG, PNG, or WebP images.",
            ),
        ),
        (
            &["photo.heic"],
            &[],
            &[],
            Some(
                "'photo.heic' is not a supported image type. Attach GIF, JPEG, PNG, or WebP images.",
            ),
        ),
    ];
    for (names, pictures, others, said) in cases {
        // At rest, and while its turn runs.
        for (between, name, runs) in [("\r", "tools", false), ("\n", "queue", true)] {
            let home = Home::new();
            let mut runtime = scene(name);
            assert_eq!(main_of(&runtime).is_running(), runs);
            let thread = open_thread(&runtime);
            runtime.click("message");
            enter_text(&mut runtime, "Look at");
            paste(&mut runtime, copied(&files(&home, names), between));
            let (are, rest) = attached(&runtime, &thread);
            assert_eq!(are, pictures, "{names:?}");
            assert_eq!(rest, others, "{names:?}");
            // Each stands in the words, in the order of the list.
            let mut expected = "Look at".to_owned();
            let kept = |name: &&&str| pictures.contains(name) || others.contains(name);
            for name in names.iter().filter(kept) {
                let gap = if expected.ends_with(' ') { "" } else { " " };
                expected.push_str(&format!("{gap}<{name}> "));
            }
            assert_eq!(words(&runtime), expected, "{names:?}");
            assert_eq!(main_of(&runtime).notice.as_deref(), said, "{names:?}");
        }
    }
}

#[test]
fn a_file_goes_before_the_picture_and_the_words_beside_it() {
    let home = Home::new();
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    runtime.click("message");
    // A file manager puts the file's icon there too, and one of Linux whole paths for names.
    let icon = ClipboardImage::from_rgba(1, 1, &[1; 4]).expect("a picture");
    let content = copied(&files(&home, &["notes.txt"]), "\n").with_image(icon.clone());
    paste(&mut runtime, content);
    let path = files(&home, &["one.png"]);
    let content = ClipboardContent::new(path[0].display().to_string()).with_files(path);
    paste(&mut runtime, content.with_image(icon));
    let expected = (vec!["one.png".to_owned()], vec!["notes.txt".to_owned()]);
    assert_eq!(attached(&runtime, &thread), expected);
    // As in the web app a picture has no chip while the message has no words of its own.
    assert_eq!(words(&runtime), "<notes.txt> ");
}

/// A queued message's words take no attachments: there the names are what is pasted.
#[test]
fn files_pasted_into_a_queued_messages_words_are_their_names() {
    let home = Home::new();
    let mut runtime = scene("queue-edit");
    let thread = open_thread(&runtime);
    assert!(main_of(&runtime).editing_queued().is_some());
    runtime.click("message");
    let before = attached(&runtime, &thread);
    paste(
        &mut runtime,
        copied(&files(&home, &["one.png", "a.txt"]), "\n"),
    );
    assert!(main_of(&runtime).draft.text.contains("one.png\na.txt"));
    assert_eq!(attached(&runtime, &thread), before);
}

#[test]
fn text_alone_is_pasted_as_text() {
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    runtime.click("message");
    paste(&mut runtime, ClipboardContent::new("one.png\ntwo.png"));
    assert_eq!(&*main_of(&runtime).draft.text, "one.png\ntwo.png");
    assert_eq!(attached(&runtime, &thread), (Vec::new(), Vec::new()));
}

#[test]
fn a_folder_and_a_file_that_is_gone_are_refused_by_name() {
    let home = Home::new();
    let folder = home.path().join("pictures");
    std::fs::create_dir(&folder).expect("a folder");
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    runtime.click("message");
    let mut paths = files(&home, &["one.png"]);
    paths.splice(0..0, [folder, home.path().join("gone.png")]);
    paste(&mut runtime, copied(&paths, "\r"));
    assert_eq!(attached(&runtime, &thread).0, ["one.png"]);
    let said = main_of(&runtime).notice.clone().expect("it is said");
    let expected = "'pictures' is empty or could not be read.\n\
                    'gone.png' is empty or could not be read.";
    assert_eq!(said, expected);
}

#[test]
fn no_more_than_the_most_are_attached() {
    let home = Home::new();
    let names: Vec<String> = (0..102).map(|at| format!("{at}.png")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    runtime.click("message");
    paste(&mut runtime, copied(&files(&home, &names), "\r"));
    assert_eq!(attached(&runtime, &thread).0, names[..100]);
    let said = main_of(&runtime).notice.as_deref();
    assert_eq!(said, Some("You can attach up to 100 files per message."));
}

#[test]
fn files_pasted_into_a_side_chat_go_with_its_message() {
    let home = Home::new();
    let mut runtime = scene("side-pictures");
    let thread = open_thread(&runtime);
    let before = attached(&runtime, "aside").0.len();
    runtime.click("side-field-aside");
    paste(
        &mut runtime,
        copied(&files(&home, &["one.png", "a.txt"]), "\r"),
    );
    let (pictures, others) = attached(&runtime, "aside");
    assert_eq!(pictures.len(), before + 1);
    assert_eq!(pictures.last().map(String::as_str), Some("one.png"));
    assert_eq!(others.last().map(String::as_str), Some("a.txt"));
    let chat = main_of(&runtime).side_chat("aside").expect("the side chat");
    assert_eq!(&*chat.field.text, "a.txt · 10 B ");
    assert!(
        !attached(&runtime, &thread)
            .0
            .contains(&"one.png".to_owned())
    );
}

/// A window reads them beside it: a slow disk does not hold it up, and a message that is sent
/// meanwhile waits for all of them.
#[test]
fn the_window_goes_on_while_the_files_are_read() {
    let home = Home::new();
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    let gate = hold_pictures(&mut runtime);
    main_mut(&mut runtime).set_picture_waker(Some(std::sync::Arc::new(|| {})));
    runtime.click("message");
    let names = ["one.png", "photo.jpg", "3.png"];
    paste(&mut runtime, copied(&files(&home, &names), "\r"));
    assert_eq!(main_of(&runtime).pictures_coming(&thread), 3);
    assert_eq!(attached(&runtime, &thread).0, Vec::<String>::new());
    enter_text(&mut runtime, "Compare them.");
    runtime.click("send");
    settle(&mut runtime);
    let sent = |runtime: &Runtime<App>| {
        actions(runtime).iter().find_map(|action| match action {
            Action::Send { message, .. } => Some(message.clone()),
            _ => None,
        })
    };
    assert!(sent(&runtime).is_none() && main_of(&runtime).sending_is_held());
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    let message = sent(&runtime).expect("it went with its pictures");
    assert_eq!(message.text, "Compare them.");
    let went: Vec<&str> = message
        .pictures
        .iter()
        .map(|one| one.name.as_str())
        .collect();
    assert_eq!(went, names);
}

#[test]
fn a_file_that_goes_while_it_is_read_is_named_and_takes_the_message_back() {
    let home = Home::new();
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    let gate = hold_pictures(&mut runtime);
    main_mut(&mut runtime).set_picture_waker(Some(std::sync::Arc::new(|| {})));
    runtime.click("message");
    let paths = files(&home, &["one.png", "a.txt"]);
    paste(&mut runtime, copied(&paths, "\r"));
    enter_text(&mut runtime, "Both.");
    runtime.click("send");
    std::fs::remove_file(&paths[0]).expect("the file");
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    assert!(!main_of(&runtime).sending_is_held());
    assert!(!{ actions(&runtime).iter() }.any(|one| matches!(one, Action::Send { .. })));
    assert_eq!(attached(&runtime, &thread).1, ["a.txt"]);
    assert_eq!(words(&runtime), "<a.txt> Both.");
    let shown = format!("{:?}", runtime.elements());
    assert!(shown.contains("'one.png' is empty or could not be read."));
}

/// The files are copied in another window, so the app's own is left and comes back in between. The
/// message field keeps the keyboard over that: nobody presses it again.
#[test]
fn the_field_keeps_the_keyboard_while_files_are_copied_elsewhere() {
    let home = Home::new();
    let mut runtime = scene("tools");
    let thread = open_thread(&runtime);
    runtime.click("message");
    for (names, all) in [(&["one.png"][..], 1), (&["two.png", "three.png"], 3)] {
        runtime.window_focus(false);
        settle(&mut runtime);
        runtime.window_focus(true);
        settle(&mut runtime);
        paste(&mut runtime, copied(&files(&home, names), "\r"));
        assert_eq!(attached(&runtime, &thread).0.len(), all);
    }
    enter_text(&mut runtime, "Look");
    assert_eq!(&*main_of(&runtime).draft.text, "Look");
}
