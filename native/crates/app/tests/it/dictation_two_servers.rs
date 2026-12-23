//! A recording into a field of a pull request's page, when the other server's pane gets the
//! keyboard.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::comment_help::Field;
use talia_native::app::pull_code::Tab;
use talia_native::app::{App, Main};
use talia_native::{browser_scenes, comment_help_scenes, dictation_scenes};
use talia_native_client::dictation::{Ask, Failure, Heard};

use crate::browser_pick::{marking_scene, say, selection, start};
use crate::pulls::{asked, press};
use crate::{scene, settle};

const COMMENT: &str = "pullRequests.comment";

/// "Desk" with the keyboard and the page, "Tower" beside it; Desk can be dictated to.
fn two(lines: bool) -> Runtime<App> {
    let mut runtime = scene("pull-talk");
    comment_help_scenes::on_two_servers(&mut runtime.state, lines);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    runtime
}

fn poll(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The screen of "Desk", wherever the keyboard is.
fn desk(runtime: &mut Runtime<App>) -> &mut Main {
    if runtime.state.machines.current.as_deref() == Some("env-desk") {
        return runtime.state.main_mut().expect("the main screen");
    }
    let desk = runtime.state.scripted_aside("env-desk");
    desk.expect("Desk, beside")
}

fn at_tower(runtime: &Runtime<App>) -> bool {
    runtime.state.machines.current.as_deref() == Some("env-tower")
}

/// The keyboard goes to Tower's pane.
fn leave(runtime: &mut Runtime<App>, with_keys: bool) {
    if with_keys {
        for _ in 0..4 {
            if at_tower(runtime) {
                break;
            }
            let mods = Mods {
                alt: true,
                shift: true,
                ..Mods::default()
            };
            runtime.key(KeyEvent {
                key: Key::Right,
                mods,
            });
            settle(runtime);
        }
    } else {
        // A press in Tower's message field, where a person goes to write to it. (A press on
        // empty ground there leaves the caret, and so the keyboard, in Desk's field.)
        let fields = runtime.elements().into_iter();
        let mut fields = fields.filter(|one| one.label.as_deref() == Some("Message"));
        let [x, y, width, height] = fields.next().expect("Tower's field").rect;
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        assert!(x > 800.0, "the field of the pane on the right");
        runtime.pointer_move(x, y);
        settle(runtime);
        runtime.pointer_down(x, y);
        settle(runtime);
        runtime.pointer_up(x, y);
        settle(runtime);
    }
    poll(runtime);
    assert!(at_tower(runtime), "Tower has the keyboard: {with_keys}");
}

fn heard(runtime: &mut Runtime<App>, what: Heard) {
    dictation_scenes::told(desk(runtime), what);
    poll(runtime);
}

fn count(runtime: &mut Runtime<App>, what: fn(&Ask) -> bool) -> usize {
    let asks = dictation_scenes::asked(desk(runtime));
    asks.iter().filter(|ask| what(ask)).count()
}

fn finished(runtime: &mut Runtime<App>) -> usize {
    count(runtime, |ask| matches!(ask, Ask::Finish { .. }))
}

fn cancelled(runtime: &mut Runtime<App>) -> usize {
    count(runtime, |ask| matches!(ask, Ask::Cancel { .. }))
}

fn said(runtime: &mut Runtime<App>) -> Vec<String> {
    let said = desk(runtime).notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

fn words(main: &mut Main, field: Field) -> String {
    let field = main.help_edit(field);
    field.map_or_else(String::new, |edit| edit.text.to_string())
}

fn record(runtime: &mut Runtime<App>, key: &str) {
    // Desk's page is in the left half.
    for _ in 0..40 {
        match runtime.find(key) {
            Some(found) if (150.0..800.0).contains(&found.1) => break,
            Some(found) => runtime.wheel(500.0, 450.0, 450.0 - found.1),
            None => runtime.wheel(500.0, 450.0, -300.0),
        }
        settle(runtime);
    }
    press(runtime, key);
    assert!(desk(runtime).is_recording());
}

#[test]
fn a_fields_recording_ends_and_goes_into_its_field_when_the_other_server_gets_the_keyboard() {
    for with_keys in [false, true] {
        for (lines, key, field) in [
            (false, "dictate:pull-draft", Field::Draft),
            (true, "dictate:pull-line-comment", Field::Line),
        ] {
            let mut runtime = two(lines);
            record(&mut runtime, key);
            leave(&mut runtime, with_keys);
            assert!(!desk(&mut runtime).is_recording());
            assert_eq!(finished(&mut runtime), 1, "{field:?} {with_keys}");
            // The words come late, after much has happened.
            poll(&mut runtime);
            heard(&mut runtime, Heard::Transcript("Seen.".to_owned()));
            assert_eq!(cancelled(&mut runtime), 0, "{field:?} {with_keys}");
            assert_eq!(words(desk(&mut runtime), field), "Seen.");
            let tower = runtime.state.main_mut().expect("the main screen");
            assert_eq!(words(tower, field), "", "never into the other server's");
        }
    }
}

#[test]
fn a_send_pressed_before_leaving_does_not_go_off() {
    let mut runtime = two(false);
    record(&mut runtime, "dictate:pull-draft");
    press(&mut runtime, "pull-send");
    leave(&mut runtime, true);
    assert!(said(&mut runtime).contains(&"Not sent: you left this server.".to_owned()));
    heard(&mut runtime, Heard::Transcript("Seen.".to_owned()));
    assert_eq!(words(desk(&mut runtime), Field::Draft), "Seen.");
    assert!(asked(&runtime, COMMENT).is_empty());
    let desk_sent = desk(&mut runtime);
    let sent = match &desk_sent.server {
        talia_native::app::Server::Scripted(actions) => format!("{actions:?}"),
        talia_native::app::Server::Live(_) => unreachable!("a scene"),
    };
    assert!(!sent.contains(COMMENT), "{sent}");
}

#[test]
fn writing_down_that_fails_after_leaving_offers_the_recording_again() {
    let mut runtime = two(false);
    record(&mut runtime, "dictate:pull-draft");
    leave(&mut runtime, false);
    let failure = Failure {
        message: "The provider did not answer.".to_owned(),
        again: true,
    };
    heard(&mut runtime, Heard::Failed(failure));
    let lost = "Voice input was lost".to_owned();
    assert!(said(&mut runtime).contains(&lost));
    // The button of the message, beside Desk's pane.
    let again = runtime.elements().into_iter().find(|one| {
        one.label.as_deref() == Some("Try again") && one.rect[2] > 0.0 && one.key.is_some()
    });
    let [x, y, width, height] = again.expect("Try again").rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_down(x, y);
    settle(&mut runtime);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(
        count(&mut runtime, |ask| matches!(ask, Ask::Again { .. })),
        1
    );
    assert!(!said(&mut runtime).contains(&lost));
    heard(&mut runtime, Heard::Transcript("Seen.".to_owned()));
    assert_eq!(words(desk(&mut runtime), Field::Draft), "Seen.");
}

#[test]
fn words_for_a_field_that_closed_meanwhile_are_still_waited_for_and_spoken_of() {
    let mut runtime = two(true);
    record(&mut runtime, "dictate:pull-line-comment");
    leave(&mut runtime, true);
    desk(&mut runtime).choose_pull_tab(Tab::Summary);
    settle(&mut runtime);
    poll(&mut runtime);
    assert_eq!(cancelled(&mut runtime), 0);
    heard(&mut runtime, Heard::Transcript("Too late.".to_owned()));
    let said = said(&mut runtime);
    let gone = "field you were dictating into is gone";
    assert!(said.iter().any(|title| title.contains(gone)), "{said:?}");
    let main = desk(&mut runtime);
    assert_eq!(words(main, Field::Line), "");
}

#[test]
fn the_recording_of_a_marks_comment_goes_into_the_mark() {
    let mut runtime = marking_scene();
    browser_scenes::on_two_servers(&mut runtime.state);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    press(&mut runtime, "dictate:browser-mark-comment");
    assert!(desk(&mut runtime).is_recording());
    leave(&mut runtime, true);
    assert!(!desk(&mut runtime).is_recording());
    assert_eq!(finished(&mut runtime), 1);
    heard(&mut runtime, Heard::Transcript("Make it bluer.".to_owned()));
    assert_eq!(cancelled(&mut runtime), 0);
    let main = desk(&mut runtime);
    let thread = main.thread_id().expect("a thread").to_owned();
    let comment = main.mark_comment(&thread, "tab-1").expect("a comment");
    assert_eq!(comment.text.to_string(), "Make it bluer.");
}

/// The marking ends before its words are written down: they are not cancelled with it.
#[test]
fn the_words_of_a_mark_that_ends_after_its_server_was_left_stay_in_a_message() {
    let mut runtime = marking_scene();
    browser_scenes::on_two_servers(&mut runtime.state);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    press(&mut runtime, "dictate:browser-mark-comment");
    assert!(desk(&mut runtime).is_recording());
    leave(&mut runtime, true);
    assert_eq!(finished(&mut runtime), 1);
    // The marked page is left for another thread.
    assert!(desk(&mut runtime).picking_element());
    desk(&mut runtime).open_thread("t2");
    settle(&mut runtime);
    poll(&mut runtime);
    assert!(!desk(&mut runtime).picking_element());
    heard(&mut runtime, Heard::Transcript("Make it bluer.".to_owned()));
    let notices = desk(&mut runtime).notices_said();
    let words = notices.iter().filter_map(|(_, _, text)| text.as_deref());
    assert!(
        words.clone().any(|text| text == "Make it bluer."),
        "{notices:?}"
    );
}
