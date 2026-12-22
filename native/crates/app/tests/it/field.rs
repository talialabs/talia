//! The message field: several lines, pictures, and what it does while a turn runs.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::send::Picture;

use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn command(key: Key) -> KeyEvent {
    let mut event = KeyEvent::from(key);
    event.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    event
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
}

fn sent(runtime: &Runtime<App>) -> &talia_native_client::send::Outgoing {
    match actions(runtime).last() {
        Some(Action::Send { message, .. }) => message,
        last => panic!("nothing was sent: {last:?}"),
    }
}

fn png() -> Picture {
    Picture::new("pasted.png", b"\x89PNG\r\n\x1a\n".to_vec()).expect("a picture")
}

#[test]
fn shift_return_begins_a_line_and_return_sends_all_of_them() {
    let mut runtime = scene("tools");
    runtime.click("message");
    type_in(&mut runtime, "one");
    let mut shift = KeyEvent::from(Key::Enter);
    shift.mods = Mods {
        shift: true,
        ..Mods::NONE
    };
    runtime.key(shift);
    enter(&mut runtime, "two");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).text, "one\ntwo");
    assert!(!sent(&runtime).queue);
}

#[test]
fn while_a_turn_runs_return_steers_and_command_return_queues() {
    let mut runtime = scene("streaming");
    runtime.click("message");
    enter(&mut runtime, "Now");
    settle(&mut runtime);
    assert!(!sent(&runtime).queue);
    type_in(&mut runtime, "Later");
    runtime.key(command(Key::Enter));
    settle(&mut runtime);
    assert!(sent(&runtime).queue);
    assert_eq!(sent(&runtime).text, "Later");
}

#[test]
fn a_pasted_picture_goes_with_the_next_message() {
    let mut runtime = scene("tools");
    runtime.state.clipboard = || Some(png());
    runtime.click("message");
    runtime.key(command(Key::Text("v".into())));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pictures().len(), 1);
    assert!(runtime.find("remove-picture").is_some());
    // With a picture there is something to send, and no words are needed.
    runtime.click("send");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).pictures.len(), 1);
    assert!(main_of(&runtime).pictures().is_empty());
}

#[test]
fn a_dropped_file_is_attached_if_it_is_a_picture() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("lamp.png");
    let notes = folder.path().join("notes.txt");
    std::fs::write(&picture, &png().bytes).expect("a file");
    std::fs::write(&notes, "no picture").expect("a file");
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.attach_files(&[picture, notes]);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pictures().len(), 1);
    assert_eq!(main_of(&runtime).pictures()[0].name, "lamp.png");
    assert!(main_of(&runtime).notice.is_some());
    runtime.click("remove-picture");
    settle(&mut runtime);
    assert!(main_of(&runtime).pictures().is_empty());
}

#[test]
fn a_queued_message_can_be_taken_away_or_steered() {
    let mut runtime = scene("field");
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    runtime.click("steer-queued");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Queued { run, into: Some(into), .. }) if run == "r2" && into == "r1"),
        "{last:?}"
    );
    runtime.click("remove-queued");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Queued { run, into: None, .. }) if run == "r2"),
        "{last:?}"
    );
}
