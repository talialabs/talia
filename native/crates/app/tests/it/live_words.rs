//! The words of a dictation in the empty message field, and the microphone that keeps its size.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::dictation::PALE;
use talia_native::dictation_scenes::{config, told};
use talia_native::scenes::NOW;
use talia_native_client::dictation::{Failure, Heard};
use talia_native_client::thread::{Continuation, RunStatus};

use crate::dictation::{
    button, click, draft, drawn, finished, heard, label, offers, ready, right_click_microphone,
    sent, written,
};
use crate::double_press::{done, has, middle, places, press, wait};
use crate::ways::{follow_suggestions, suggest};
use crate::window::{actions, main_of};
use crate::{scene, settle};

fn partial(runtime: &mut Runtime<App>, committed: &str, tentative: &str) {
    let (committed, tentative) = (committed.to_owned(), tentative.to_owned());
    heard(
        runtime,
        Heard::Partial {
            committed,
            tentative,
        },
    );
}

fn in_field(runtime: &Runtime<App>) -> Option<String> {
    drawn(runtime, "dictation-words")?;
    let words = main_of(runtime).live_words()?;
    Some(words.text().to_owned())
}

fn type_letter(runtime: &mut Runtime<App>, letter: &str) {
    runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    settle(runtime);
}

#[test]
fn live_words_stand_in_the_empty_field_and_only_the_final_ones_are_written() {
    let (mut runtime, _mic) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    assert_eq!(in_field(&runtime), None);
    partial(&mut runtime, "Check the ", "up");
    assert_eq!(in_field(&runtime).as_deref(), Some("Check the up"));
    assert_eq!(label(&runtime, "dictation-preview"), None);
    assert_eq!((draft(&runtime).as_str(), sent(&runtime).len()), ("", 0));

    // Return stops and waits; what is drawn is never what goes.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(finished(&runtime), 1);
    assert_eq!(in_field(&runtime).as_deref(), Some("Check the up"));
    assert_eq!((draft(&runtime).as_str(), sent(&runtime).len()), ("", 0));
    written(&mut runtime, "Check the upload.");
    assert_eq!(sent(&runtime), ["Check the upload."]);
    assert_eq!(in_field(&runtime), None);
    assert_eq!(draft(&runtime), "");
}

#[test]
fn live_words_leave_the_field_when_it_gets_text_of_its_own() {
    let (mut runtime, _mic) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    partial(&mut runtime, "Check the ", "up");
    // A press on the words is one on the field they stand in.
    let [x, y, _, h] = drawn(&runtime, "dictation-words").expect("the words");
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    runtime.pointer_down(x + 30.0, y + h / 2.0);
    runtime.pointer_up(x + 30.0, y + h / 2.0);
    settle(&mut runtime);
    type_letter(&mut runtime, "x");
    assert_eq!(draft(&runtime), "x");
    assert_eq!(in_field(&runtime), None);
    let box_over = label(&runtime, "dictation-preview");
    assert_eq!(box_over.as_deref(), Some("Live transcription"));
    written(&mut runtime, "Check the upload.");
    assert_eq!(draft(&runtime), "x Check the upload.");
}

#[test]
fn live_words_make_the_empty_field_as_high_as_they_are_and_no_higher_than_text() {
    let (mut runtime, _mic) = ready();
    click(&mut runtime, "dictate");
    let one = drawn(&runtime, "message").expect("the field")[3];
    partial(&mut runtime, "Check the ", "up");
    assert_eq!(drawn(&runtime, "message").expect("the field")[3], one);
    partial(&mut runtime, &"Check the upload. ".repeat(20), "");
    let some = drawn(&runtime, "message").expect("the field")[3];
    assert!(some > one, "{some} over {one}");
    let words = drawn(&runtime, "dictation-words").expect("the words")[3];
    assert_eq!(some, words);
    partial(&mut runtime, &"Check the upload. ".repeat(400), "");
    let most = drawn(&runtime, "message").expect("the field")[3];
    let long = "Check the upload. ".repeat(400);
    written(&mut runtime, &long);
    assert_eq!(drawn(&runtime, "message").expect("the field")[3], most);
}

#[test]
fn live_words_are_not_read_out_and_go_with_a_failure() {
    let (mut runtime, _mic) = ready();
    click(&mut runtime, "dictate");
    partial(&mut runtime, "Check the ", "up");
    let nodes = runtime.accessibility_tree().nodes;
    let said = |words: &str| {
        nodes.iter().any(|(_, node)| {
            node.label().is_some_and(|label| label.contains(words))
                || node.value().is_some_and(|value| value.contains(words))
        })
    };
    assert!(said("Recording"));
    assert!(!said("Check the up"));
    let failure = Failure {
        message: "Could not transcribe this recording.".to_owned(),
        again: false,
    };
    heard(&mut runtime, Heard::Failed(failure));
    assert_eq!(in_field(&runtime), None);
    assert_eq!(draft(&runtime), "");
}

#[test]
fn live_words_fade_in_and_with_reduced_motion_are_simply_there() {
    for still in [false, true] {
        let (mut runtime, _mic) = ready();
        runtime.set_system_reduced_motion(still);
        settle(&mut runtime);
        click(&mut runtime, "dictate");
        partial(&mut runtime, "Check the ", "up");
        assert_eq!(in_field(&runtime).as_deref(), Some("Check the up"));
        let main = main_of(&runtime);
        let words = main.live_words().expect("the words");
        // The clock of this app stands: they have only just come.
        assert_eq!(words.shades(Some(NOW))[0].1, 0.0);
        assert_eq!(words.shades(Some(NOW + 1_000)), [(10..12, PALE)]);
        assert_eq!(main.live_words_now(), words.shades((!still).then_some(NOW)));
    }
}

#[test]
fn live_words_over_a_draft_with_text_stay_in_their_box() {
    let runtime = scene("dictation");
    assert_eq!(in_field(&runtime), None);
    assert!(drawn(&runtime, "dictation-preview").is_some());
    let runtime = scene("dictation-empty");
    assert!(in_field(&runtime).is_some());
    assert!(drawn(&runtime, "dictation-preview").is_none());
}

#[test]
fn the_microphone_keeps_its_size_so_that_send_stays_where_it_is() {
    let (mut runtime, _mic) = ready();
    let places = |runtime: &Runtime<App>| {
        let [x, _, w, h] = drawn(runtime, "dictate").expect("the microphone");
        let send = drawn(runtime, "send").expect("the button that sends");
        ([x, w, h], [send[0], send[2]])
    };
    let help = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let one = elements
            .iter()
            .find(|one| one.key.as_deref() == Some("dictate"));
        one.and_then(|one| one.help.clone())
            .map(|help| help.to_string())
    };
    let before = places(&runtime);
    assert_eq!(before.0[1..], [32.0, 32.0]);

    click(&mut runtime, "dictate");
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
    let said = help(&runtime).expect("a tooltip");
    assert!(said.starts_with("Stop voice input"), "{said}");
    assert!(said.ends_with("\nEsc discards the recording"), "{said}");
    assert_eq!(places(&runtime), before);

    click(&mut runtime, "dictate");
    assert_eq!(button(&runtime).as_deref(), Some("Transcribing…"));
    assert_eq!(places(&runtime), before);
    right_click_microphone(&mut runtime);
    assert_eq!(offers(&runtime), ["Cancel voice input"]);

    let failure = Failure {
        message: "Could not transcribe this recording.".to_owned(),
        again: true,
    };
    heard(&mut runtime, Heard::Failed(failure));
    assert_eq!(button(&runtime).as_deref(), Some("Retry transcription"));
    assert_eq!(places(&runtime), before);
}

/// Words would be written that nobody sees (`offeredPromptSuggestion`, `!voiceInputActive`).
#[test]
fn a_suggested_prompt_is_not_to_be_had_while_a_dictation_runs() {
    let (mut runtime, _mic) = ready();
    let number = follow_suggestions(&mut runtime, config());
    suggest(&mut runtime, number, "Run the tests");
    let offered = |runtime: &Runtime<App>| runtime.find("use-suggestion").is_some();
    runtime.click("message");
    settle(&mut runtime);
    assert!(offered(&runtime));

    for words in ["", "Check the up"] {
        click(&mut runtime, "dictate");
        if !words.is_empty() {
            partial(&mut runtime, words, "");
            assert_eq!(in_field(&runtime).as_deref(), Some(words));
        }
        assert!(!offered(&runtime), "with {words:?}");
        for key in [Key::Right, Key::Tab] {
            runtime.click("message");
            runtime.key(KeyEvent::from(key));
            settle(&mut runtime);
            assert_eq!(draft(&runtime), "", "with {words:?}");
        }
        // Escape gives up the recording, not the suggestion.
        runtime.click("message");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert_eq!(in_field(&runtime), None);
        assert!(offered(&runtime), "after {words:?}");
    }
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "Run the tests");
}

/// The open thread's turn runs, or was stopped and can go on.
fn stands(runtime: &mut Runtime<App>, status: RunStatus) {
    turns(runtime, status);
    settle(runtime);
}

fn turns(runtime: &mut Runtime<App>, status: RunStatus) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let thread = Arc::make_mut(view.thread.as_mut().expect("a thread"));
    let mut runs = thread.runs.to_vec();
    let last = runs.last_mut().expect("a run");
    last.status = status;
    let run = last.id.clone();
    thread.runs = runs.into();
    thread.continuation = (status == RunStatus::Interrupted).then_some(Continuation {
        run: Some(run),
        held: false,
    });
    main.show_at_once(view);
}

/// Lets the app do what it was woken for, and no more time pass than a hand needs.
fn at_once(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    wait(runtime, 0.1);
}

/// The pointer has rested on the button `key` for a while; its place.
fn rests_on(runtime: &mut Runtime<App>, key: &str) -> [f32; 2] {
    let at = middle(places(runtime, key)[0]);
    runtime.pointer_move(at[0], at[1]);
    wait(runtime, 1.0);
    at
}

fn lies(runtime: &Runtime<App>, key: &str, at: [f32; 2]) -> bool {
    places(runtime, key).iter().any(|rect| has(*rect, at))
}

#[test]
fn a_press_for_send_stops_no_turn_when_the_dictation_ends_without_words() {
    for moves in [false, true] {
        let (mut runtime, _mic) = ready();
        stands(&mut runtime, RunStatus::Running);
        click(&mut runtime, "dictate");
        let at = rests_on(&mut runtime, "send");
        if moves {
            runtime.pointer_move(at[0], at[1] - 60.0);
        }
        let main = runtime.state.main_mut().expect("the main screen");
        told(main, Heard::Transcript("  ".to_owned()));
        at_once(&mut runtime);
        assert!(lies(&runtime, "stop", at), "Stop stands where Send was");
        press(&mut runtime, at);
        // Who moves onto Stop means it.
        let meant: &[&str] = if moves { &["stopped"] } else { &[] };
        assert_eq!(done(&runtime), meant, "moves: {moves}");
        if !moves {
            // Once it has stood there, the first press counts.
            wait(&mut runtime, 0.6);
            press(&mut runtime, at);
            assert_eq!(done(&runtime), ["stopped"]);
        }
    }
}

#[test]
fn a_press_for_stop_sends_and_resumes_nothing_that_has_just_taken_its_place() {
    let dictates = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.press_dictation();
    };
    let ends = |runtime: &mut Runtime<App>| turns(runtime, RunStatus::Interrupted);
    let ways: [(&str, &dyn Fn(&mut Runtime<App>)); 2] = [("send", &dictates), ("resume", &ends)];
    for (key, change) in ways {
        let (mut runtime, _mic) = ready();
        stands(&mut runtime, RunStatus::Running);
        let at = rests_on(&mut runtime, "stop");
        change(&mut runtime);
        at_once(&mut runtime);
        assert!(lies(&runtime, key, at), "{key} stands where Stop was");
        let all = |runtime: &Runtime<App>| (finished(runtime), actions(runtime).len());
        let before = all(&runtime);
        press(&mut runtime, at);
        at_once(&mut runtime);
        assert_eq!(all(&runtime), before, "{key}");
        wait(&mut runtime, 0.6);
        press(&mut runtime, at);
        at_once(&mut runtime);
        assert_ne!(all(&runtime), before, "{key}, later");
    }
}

#[test]
fn the_button_beside_dictated_words_sends_them_and_is_never_stop_or_resume() {
    for (status, before) in [
        (RunStatus::Completed, "send"),
        (RunStatus::Running, "stop"),
        (RunStatus::Interrupted, "resume"),
    ] {
        let (mut runtime, _mic) = ready();
        stands(&mut runtime, status);
        assert!(drawn(&runtime, before).is_some(), "{status:?}");
        click(&mut runtime, "dictate");
        partial(&mut runtime, "Check the ", "up");
        for gone in ["stop", "resume"] {
            assert!(drawn(&runtime, gone).is_none(), "{gone}, {status:?}");
        }
        click(&mut runtime, "send");
        assert_eq!(finished(&runtime), 1, "{status:?}");
        assert!(sent(&runtime).is_empty(), "{status:?}");
        written(&mut runtime, "Check the upload.");
        assert_eq!(sent(&runtime), ["Check the upload."], "{status:?}");
    }
}
