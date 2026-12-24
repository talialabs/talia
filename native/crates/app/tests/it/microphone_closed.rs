//! However a recording ends, no microphone is left open. The one here is made up and counts the
//! recordings that are still held. That letting go of one closes the device is the matter of
//! `microphone.rs`.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::dictation_scenes::{self, told};
use talia_native::{browser_scenes, comment_help_scenes};
use talia_native_client::dictation::{Failure, Heard};

use crate::browser_pick::{marking_scene, say, selection, start};
use crate::dictation::{Mic, click, commenting, ready};
use crate::threads::{answer, ask_delete, say_to};
use crate::{scene, settle};

#[derive(Clone, Copy, Debug)]
enum End {
    Finish,
    Cancel,
    Failure,
    Lost,
}

const ENDS: [End; 4] = [End::Finish, End::Cancel, End::Failure, End::Lost];

fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn heard(runtime: &mut Runtime<App>, what: Heard) {
    told(runtime.state.main_mut().expect("the main screen"), what);
    woken(runtime);
}

fn failure() -> Heard {
    Heard::Failed(Failure {
        message: "No.".to_owned(),
        again: true,
    })
}

/// Ends the recording that `button` started. A lost input is the made-up microphone's to say.
fn end(runtime: &mut Runtime<App>, mic: &Mic, button: &str, how: End) {
    match how {
        End::Finish => click(runtime, button),
        End::Cancel => {
            runtime.key(KeyEvent::from(Key::Escape));
            woken(runtime);
        }
        End::Failure => heard(runtime, failure()),
        End::Lost => {
            mic.lose();
            woken(runtime);
        }
    }
}

#[test]
fn the_message_fields_and_the_comment_popovers_recording_let_go() {
    for how in ENDS {
        for (popover, button) in [(false, "dictate"), (true, "comment-dictate")] {
            let (mut runtime, mic) = if popover { commenting() } else { ready() };
            click(&mut runtime, button);
            assert_eq!(mic.open_now(), 1, "{how:?} {button}");
            end(&mut runtime, &mic, button, how);
            assert_eq!(mic.open_now(), 0, "{how:?} {button}");
            heard(&mut runtime, Heard::Transcript("Seen.".to_owned()));
            assert_eq!(mic.open_now(), 0, "{how:?} {button}");
        }
    }
}

/// A recording into a field, with `button`, on a page of one server or of "Desk" beside "Tower".
fn into_a_field(page: Page, two: bool) -> (Runtime<App>, Mic, &'static str) {
    let mut runtime = match page {
        Page::Mark => marking_scene(),
        Page::Comment | Page::Line => scene("pull-talk"),
    };
    let button = match page {
        Page::Comment => "dictate:pull-draft",
        Page::Line => "dictate:pull-line-comment",
        Page::Mark => "dictate:browser-mark-comment",
    };
    match (page, two) {
        (Page::Mark, true) => browser_scenes::on_two_servers(&mut runtime.state),
        (Page::Mark, false) => {}
        (Page::Comment, false) => comment_help_scenes::page(&mut runtime.state, false),
        (Page::Line, false) => comment_help_scenes::lines(&mut runtime.state, false),
        (Page::Comment | Page::Line, true) => {
            let lines = matches!(page, Page::Line);
            comment_help_scenes::on_two_servers(&mut runtime.state, lines);
        }
    }
    let mic = Mic::default();
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, mic.microphone());
    settle(&mut runtime);
    if matches!(page, Page::Mark) {
        start(&mut runtime);
        say(&mut runtime, selection(1));
    }
    (runtime, mic, button)
}

#[derive(Clone, Copy, Debug)]
enum Page {
    Comment,
    Line,
    Mark,
}

#[test]
fn a_fields_and_a_marks_recording_let_go() {
    for how in ENDS {
        for page in [Page::Comment, Page::Line, Page::Mark] {
            let (mut runtime, mic, button) = into_a_field(page, false);
            click(&mut runtime, button);
            assert_eq!(mic.open_now(), 1, "{how:?} {page:?}");
            end(&mut runtime, &mic, button, how);
            assert_eq!(mic.open_now(), 0, "{how:?} {page:?}");
        }
    }
}

#[test]
fn another_server_gets_the_keyboard_or_the_window_and_no_microphone_is_left_open() {
    for added in [false, true] {
        for page in [
            None,
            Some(Page::Comment),
            Some(Page::Line),
            Some(Page::Mark),
        ] {
            let (mut runtime, mic, button) = match page {
                Some(page) => into_a_field(page, true),
                None => {
                    let mut runtime = scene("two-servers");
                    let mic = Mic::default();
                    let main = runtime.state.main_mut().expect("the main screen");
                    dictation_scenes::able(main, mic.microphone());
                    settle(&mut runtime);
                    (runtime, mic, "dictate")
                }
            };
            click(&mut runtime, button);
            assert_eq!(mic.open_now(), 1, "{page:?} {added}");
            if added {
                runtime.update(|app, _| app.add_machine());
            } else {
                for _ in 0..4 {
                    if runtime.state.machines.current.as_deref() != Some("env-tower") {
                        let mods = Mods {
                            alt: true,
                            shift: true,
                            ..Mods::default()
                        };
                        runtime.key(KeyEvent {
                            key: Key::Right,
                            mods,
                        });
                        settle(&mut runtime);
                    }
                }
                let current = runtime.state.machines.current.as_deref();
                assert_eq!(current, Some("env-tower"), "{page:?}");
            }
            woken(&mut runtime);
            assert_eq!(mic.open_now(), 0, "{page:?} {added}");
        }
    }
}

#[test]
fn a_thread_deleted_here_takes_its_recording_with_it() {
    let mut runtime = scene("tools");
    let mic = Mic::default();
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, mic.microphone());
    main.open_thread("t3");
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    assert_eq!(mic.open_now(), 1);
    ask_delete(&mut runtime, "t3");
    say_to(&mut runtime, "delete-confirm");
    answer(
        &mut runtime,
        "orchestration.dispatchCommand",
        Ok(json!({"sequence": 1})),
    );
    woken(&mut runtime);
    assert_eq!(mic.open_now(), 0);
}
