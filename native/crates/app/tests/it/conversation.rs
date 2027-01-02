//! What is done with a thread's messages and runs.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::conversation::{Loaded, Opened};
use talia_native::scenes::NOW;
use talia_native::viewer_scenes::serve;
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::time::clock;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::double_press;
use crate::on_its_way::{WAYS, return_key};
use crate::send_flow::{hear, type_in};
use crate::threads::wait_out_a_double_click;
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

const ERROR: &str = "API Error: 529 Overloaded. The service is busy; try again in a moment.";

/// The texts on the screen that say `words`.
fn saying(runtime: &Runtime<App>, words: &str) -> usize {
    (runtime.elements().iter())
        .filter(|one| !one.exiting)
        .filter(|one| one.text.as_deref().is_some_and(|text| text.contains(words)))
        .count()
}

/// The calls made since there were `before`.
fn called(runtime: &Runtime<App>, before: usize) -> Vec<Value> {
    (actions(runtime).iter().skip(before))
        .filter_map(|action| match action {
            Action::Call { call, .. } => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

/// Changes the failed thread of the scene "run-failed", its line of the list and its rows.
fn retell(
    runtime: &mut Runtime<App>,
    change: impl FnOnce(&mut Option<String>, &mut ThreadView) + 'static,
) {
    let mut change = Some(change);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = shell.threads.iter_mut().find(|row| row.id == "t1");
        let row = Arc::make_mut(row.expect("its line"));
        (change.take().expect("once"))(&mut row.error, &mut thread);
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn a_failed_run_is_said_once_by_its_row_which_has_the_time_and_retry() {
    let mut runtime = scene("run-failed");
    // A time of its own, which no message has.
    let at = NOW - 3_600_000;
    retell(&mut runtime, move |_, thread| {
        let mut items = thread.items.to_vec();
        let error = items.iter_mut().find(|item| item.id == "error");
        Arc::make_mut(error.expect("the error")).started = Some(at);
        thread.items = items.into();
    });
    assert!(runtime.find("failed-run").is_none(), "no strip beside it");
    assert_eq!(saying(&runtime, ERROR), 1);
    assert_eq!(saying(&runtime, "Run failed"), 0);
    assert_eq!(saying(&runtime, "Provider error"), 1);
    assert_eq!(saying(&runtime, &clock(at, NOW)), 1, "when");
    assert!(runtime.find("retry").is_some());
}

#[test]
fn retry_on_the_row_hears_no_press_as_it_comes_up_and_sends_once() {
    let mut runtime = scene("run-failed");
    let sent = actions(&runtime).len();
    // It has just come up, maybe under a resting pointer.
    click(&mut runtime, "retry");
    assert_eq!(called(&runtime, sent), Vec::<Value>::new());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "retry");
    // Under way: a second press does nothing, at once and later than a double one.
    click(&mut runtime, "retry");
    runtime.frame(1.0);
    click(&mut runtime, "retry");
    let asked = called(&runtime, sent);
    let [message] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(message["type"], "message.dispatch");
    assert_eq!(message["retryOfRunId"], "r1");
    assert_eq!(message["text"], "Import last year's tide log.");
    assert!(saying(&runtime, "Retrying...") > 0);

    // Taken, but the server has not said yet how the run goes on: still no second press.
    let number = (actions(&runtime).iter().skip(sent))
        .find_map(|action| match action {
            Action::Call { number, .. } => Some(*number),
            _ => None,
        })
        .expect("a call");
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Ok(json!({}));
    main.heard(Event::Answered { number, answer });
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "retry");
    assert_eq!(called(&runtime, sent).len(), 1);
}

#[test]
fn retry_takes_no_second_press_of_a_double_one_that_began_as_it_came_up() {
    let mut runtime = scene("run-failed");
    let sent = actions(&runtime).len();
    runtime.frame(0.3);
    let first = double_press::now(&mut runtime);
    click(&mut runtime, "retry");
    // It has been there long enough now, and the window still takes this for a double press.
    double_press::wait_until(&mut runtime, first + 0.6);
    click(&mut runtime, "retry");
    assert_eq!(called(&runtime, sent), Vec::<Value>::new());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "retry");
    assert_eq!(called(&runtime, sent).len(), 1);
}

#[test]
fn retry_on_the_row_answers_the_keyboard_at_once() {
    let mut runtime = scene("run-failed");
    let sent = actions(&runtime).len();
    runtime.update(|_, tx| tx.focus("retry", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(called(&runtime, sent).len(), 1);
}

#[test]
fn words_that_no_row_says_stay_over_the_field_and_putting_them_away_keeps_retry() {
    let mut runtime = scene("run-failed");
    retell(&mut runtime, |error, _| {
        *error = Some("The sandbox could not be started.".into());
    });
    assert!(runtime.find("failed-run").is_some());
    assert_eq!(saying(&runtime, "The sandbox could not be started."), 1);
    // One Retry, on the row of the run's failure.
    assert_eq!(saying(&runtime, "Retry"), 1);
    crate::stands(&mut runtime);
    click(&mut runtime, "dismiss");
    assert!(runtime.find("failed-run").is_none());
    let sent = actions(&runtime).len();
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "retry");
    assert_eq!(called(&runtime, sent).len(), 1);
}

#[test]
fn a_failed_run_without_a_row_keeps_its_strip_with_a_retry_that_waits_too() {
    let mut runtime = scene("run-failed");
    retell(&mut runtime, |_, thread| {
        let rows = thread.items.iter().filter(|item| item.id != "error");
        thread.items = rows.cloned().collect();
    });
    assert!(runtime.find("failed-run").is_some());
    let sent = actions(&runtime).len();
    click(&mut runtime, "retry");
    assert_eq!(called(&runtime, sent), Vec::<Value>::new());
    wait_out_a_double_click(&mut runtime);
    // The second press of a double click finds the turn at work, and sends nothing more.
    runtime.click("retry");
    if runtime.find("retry").is_some() {
        runtime.click("retry");
    }
    settle(&mut runtime);
    assert_eq!(called(&runtime, sent).len(), 1);
    assert!(runtime.find("retry").is_none(), "it works");
}

/// The turn that "Retry" begins is ahead of it, though the server has not told of that one.
#[test]
fn a_message_after_retry_goes_the_way_it_was_sent() {
    for (setting, other, queued) in WAYS {
        let case = format!("{setting}, the other key: {other}");
        let mut runtime = scene("run-failed");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference("followUpBehavior", json!(setting));
        });
        wait_out_a_double_click(&mut runtime);
        click(&mut runtime, "retry");
        runtime.click("message");
        for letter in "Also the lamp".chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(&mut runtime);
        runtime.key(return_key(other));
        settle(&mut runtime);
        let sent = actions(&runtime)
            .iter()
            .rev()
            .find_map(|action| match action {
                Action::Send { message, .. } => Some(message.clone()),
                _ => None,
            });
        let sent = sent.expect(&case);
        assert_eq!(sent.text, "Also the lamp", "{case}");
        assert_eq!(sent.queue, queued, "{case}");
        assert!(sent.follows, "{case}");
        // At once where it belongs.
        assert_eq!(runtime.find("queue-rows").is_some(), queued, "{case}");
    }
}

/// What is sent after a "Retry" with another access does not arrive before it, and does not go by
/// itself where the access is refused: it was written for the one that was chosen.
#[test]
fn a_message_after_retry_waits_until_the_access_is_set() {
    for taken in [true, false] {
        let mut runtime = scene("run-failed");
        let main = runtime.state.main_mut().expect("the main screen");
        main.choose_access("approval-required");
        wait_out_a_double_click(&mut runtime);
        click(&mut runtime, "retry");
        let Some(&Action::Call { number, .. }) = actions(&runtime).last() else {
            panic!("a call");
        };
        runtime.click("message");
        type_in(&mut runtime, "Also the lamp");
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        let sent = |runtime: &Runtime<App>| {
            let mut all = actions(runtime).iter();
            all.any(|action| matches!(action, Action::Send { .. }))
        };
        assert!(!sent(&runtime) && runtime.find("held-send").is_some());
        let answer = if taken {
            Ok(json!({}))
        } else {
            Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: "The connection broke.".into(),
            })
        };
        hear(&mut runtime, Event::Answered { number, answer });
        settle(&mut runtime);
        assert_eq!(sent(&runtime), taken);
        assert!(runtime.find("held-send").is_none());
        let left = if taken { "" } else { "Also the lamp" };
        assert_eq!(main_of(&runtime).draft_words(), left);
    }
}

/// That holds for the thread, not for the page that was left meanwhile.
#[test]
fn a_message_after_retry_waits_when_the_thread_is_opened_again() {
    let mut runtime = scene("run-failed");
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_access("approval-required");
    let thread = main.thread_id().expect("a thread").to_owned();
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "retry");
    for open in ["t2", thread.as_str()] {
        runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread(open));
        settle(&mut runtime);
    }
    runtime.click("message");
    type_in(&mut runtime, "Also the lamp");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let mut all = actions(&runtime).iter();
    assert!(!all.any(|action| matches!(action, Action::Send { .. })));
    assert_eq!(main_of(&runtime).draft_words(), "Also the lamp");
}

#[test]
fn nothing_flashes_over_the_field_before_the_rows_are_here() {
    let mut runtime = scene("run-failed");
    retell(&mut runtime, |_, thread| {
        thread.items = Arc::default();
        thread.loaded = false;
    });
    assert!(runtime.find("failed-run").is_none(), "still loading");
    // Where they cannot be had, the error is said over the field.
    retell(&mut runtime, |_, thread| {
        thread.problem = Some("The thread cannot be read.".into());
    });
    assert!(runtime.find("failed-run").is_some());
}

#[test]
fn a_turn_folded_into_one_line_keeps_retry_there() {
    // One line per finished turn, and "Fold each turn's work" in Labs with and without it.
    for (one, labs, folded) in [
        // The turn had no work to fold: its error has its own row.
        (true, false, false),
        (true, true, true),
        (false, true, true),
        (false, false, false),
    ] {
        let mut runtime = scene("run-failed");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference("oneFoldPerTurn", json!(one));
            main.keep_preference("turnWorkFoldEnabled", json!(labs));
        });
        settle(&mut runtime);
        assert_eq!(runtime.find("turn-fold:r1").is_some(), folded);
        assert!(runtime.find("failed-run").is_none());
        assert_eq!(saying(&runtime, ERROR), 1);
        let sent = actions(&runtime).len();
        wait_out_a_double_click(&mut runtime);
        click(&mut runtime, "retry");
        assert_eq!(called(&runtime, sent).len(), 1);
    }
}

/// The element under a key, with its place and name.
fn keyed(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    (runtime.elements().into_iter())
        .find(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .expect("an element under the key")
}

/// The room between the last words of the error and the button under them.
fn under_the_words(runtime: &Runtime<App>) -> f32 {
    let elements = runtime.elements();
    let words = (elements.iter())
        .find(|one| one.text.as_deref() == Some(ERROR))
        .expect("the words");
    let retry = keyed(runtime, "retry");
    retry.rect[1] - (words.rect[1] + words.rect[3])
}

#[test]
fn retry_stands_as_far_under_the_words_on_the_row_as_at_a_folded_turn() {
    let mut runtime = scene("run-failed");
    assert_eq!(under_the_words(&runtime), 8.0);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("turnWorkFoldEnabled", json!(true));
    });
    settle(&mut runtime);
    assert!(runtime.find("turn-fold:r1").is_some(), "folded");
    assert_eq!(under_the_words(&runtime), 8.0);
}

#[test]
fn a_title_of_two_lines_keeps_its_sign_and_time_on_the_first() {
    let runtime = scene_in("run-failed-long", (720.0, 800.0), || NOW);
    let elements = runtime.elements();
    let title = (elements.iter())
        .find(|one| { one.text.as_deref() }.is_some_and(|text| text.starts_with("Provider error")))
        .expect("the title");
    assert_eq!(title.rect[3], 45.5, "two lines");
    let first = title.rect[1] + 22.75 / 2.0;
    let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
    let sign = keyed(&runtime, "error-sign");
    assert!((middle(sign.rect) - first).abs() <= 0.5);
    // The only other words in the line that the title's row is in.
    let row = title.path.rsplit_once('/').expect("a row").0;
    let line = row.rsplit_once('/').expect("a line").0;
    let time = (elements.iter())
        .find(|one| one.text.is_some() && one.path != title.path && one.path.starts_with(line))
        .expect("its time");
    assert!((middle(time.rect) - first).abs() <= 0.5);
}

#[test]
fn a_provider_subagent_takes_no_messages_and_so_no_retry() {
    let mut runtime = scene("run-failed");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = shell.threads.iter_mut().find(|row| row.id == "t1");
        Arc::make_mut(row.expect("its line")).runs_under = Some("t2".into());
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(runtime.find("retry").is_none());
    assert_eq!(saying(&runtime, ERROR), 1);
}

#[test]
fn scroll_to_end_names_the_error_that_is_out_of_sight() {
    let mut runtime = scene("run-failed");
    retell(&mut runtime, |_, thread| {
        let mut items: Vec<_> = thread.items.to_vec();
        // One long answer: of several the turn's line would hide all but the last.
        let answer = Arc::make_mut(&mut items[1]);
        let Kind::Assistant { text, .. } = &mut answer.kind else {
            panic!("the answer");
        };
        *text = "I'll read the logs one after the other.\n\n".repeat(60);
        thread.items = items.into();
    });
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_turn(0);
        talia_native::navigate_view::show(main, tx);
    });
    settle(&mut runtime);
    let button = runtime.elements().into_iter();
    let button = { button }.find(|one| one.key.as_deref() == Some("to-end"));
    assert_eq!(
        button.and_then(|one| one.accessible_name).as_deref(),
        Some("Scroll to end · Provider error")
    );
}

#[test]
fn a_sent_picture_opens_over_the_window_and_closes_again() {
    let mut runtime = scene("sent-pictures");
    // The scene has them all before one is seen.
    assert!(pictures_asked(&runtime).is_empty());

    // Its close button: a file's card has a part named "preview" too.
    assert!(runtime.find("close-preview").is_none());
    click(&mut runtime, "picture:chart");
    assert!(runtime.find("close-preview").is_some());
    click(&mut runtime, "close-preview");
    assert!(runtime.find("close-preview").is_none());
}

#[test]
fn a_picture_that_could_not_be_reached_is_asked_for_again_and_a_refused_one_is_not() {
    let mut runtime = scene("sent-pictures");
    let sent = sent_in(main_of(&runtime).view.thread.as_ref().expect("a thread"));
    show_pictures(&mut runtime, &sent, true);
    let times = |runtime: &Runtime<App>, id: &str| {
        let asked = pictures_asked(runtime);
        asked.iter().filter(|one| *one == id).count()
    };
    let (lost, refused) = ("shot-11", "shot-10");
    assert_eq!((times(&runtime, lost), times(&runtime, refused)), (1, 1));
    for (id, tag) in [(lost, NOT_REACHED), (refused, "")] {
        let asked = { actions(&runtime).iter() }.find_map(|action| match action {
            Action::Call { number, call } if call.payload["resource"]["attachmentId"] == id => {
                Some(*number)
            }
            _ => None,
        });
        let number = asked.expect("asked for");
        let main = runtime.state.main_mut().expect("the main screen");
        let answer = Err(Refusal {
            tag: tag.to_owned(),
            text: "no".to_owned(),
        });
        main.heard(Event::Answered { number, answer });
    }
    let pictures = main_of(&runtime).sent_pictures();
    // The client gave it up after it told of this connection: it may have been lost before it.
    assert!(matches!(pictures.get(lost), Some(Loaded::Loading)));
    assert!(matches!(pictures.get(refused), Some(Loaded::Gone)));
    assert_eq!((times(&runtime, lost), times(&runtime, refused)), (2, 1));
    // Nothing but the connection asks again. The row has not moved, and nobody scrolled.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let view = main.view.clone();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!((times(&runtime, lost), times(&runtime, refused)), (2, 1));
}

/// The attachments that were asked for, in their order. A project's own icon is asked for with the
/// same method.
pub(crate) fn pictures_asked(runtime: &Runtime<App>) -> Vec<String> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "assets.createUrl" => {
            let id = call.payload["resource"]["attachmentId"].as_str();
            id.map(str::to_owned)
        }
        _ => None,
    });
    asked.collect()
}

/// Twelve messages like `sent`, each with a picture: `name-0` to `name-11`.
pub(crate) fn twelve_pictures(sent: &Item, name: &str) -> Vec<Arc<Item>> {
    let message = |at| {
        let mut one = sent.clone();
        one.id = format!("sent-{name}-{at}");
        one.message = Some(one.id.clone());
        if let Kind::User {
            attachments, text, ..
        } = &mut one.kind
        {
            *text = "Look at this.".to_owned();
            *attachments = vec![json!({"type": "image", "id": format!("{name}-{at}"),
                "name": "shot.png", "mimeType": "image/png", "sizeBytes": 20_000})];
        }
        Arc::new(one)
    };
    (0..12).map(message).collect()
}

/// A message somebody sent in `thread`.
pub(crate) fn sent_in(thread: &ThreadView) -> Item {
    let sent = { thread.items.iter() }.find(|item| matches!(item.kind, Kind::User { .. }));
    (**sent.expect("a message")).clone()
}

/// Opens a thread of twelve messages with a picture each, or another one without any.
fn show_pictures(runtime: &mut Runtime<App>, sent: &Item, with: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let id = if with { "t3" } else { "t4" };
        main.open_thread(id);
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        thread.id = id.to_owned();
        thread.items = match with {
            true => twelve_pictures(sent, "shot").into(),
            false => Vec::new().into(),
        };
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn a_picture_is_got_when_it_is_seen_and_a_thread_opened_again_asks_for_none() {
    let mut runtime = scene("sent-pictures");
    let sent = sent_in(main_of(&runtime).view.thread.as_ref().expect("a thread"));
    let before = pictures_asked(&runtime).len();
    show_pictures(&mut runtime, &sent, true);
    // Nothing has come yet: those on screen are on their way, the ones far above are not.
    let first = pictures_asked(&runtime).split_off(before);
    assert!(first.len() < 12, "{first:?}");
    assert!(!first.contains(&"shot-0".to_owned()), "{first:?}");
    assert!(first.contains(&"shot-11".to_owned()), "{first:?}");

    // Nor do they follow while somebody still waits for the ones on the screen.
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    let still = pictures_asked(&runtime).split_off(before);
    assert_eq!(still, first);

    // When those are here, the next ones above follow, two at a time.
    let served = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| {
            serve(app.main_mut().expect("the main screen"));
            // What came wakes the app.
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(runtime);
    };
    served(&mut runtime);
    let near = pictures_asked(&runtime).split_off(before + first.len());
    let place = |id: &String| id["shot-".len()..].parse::<usize>().expect("its place");
    let top = first.iter().map(place).min().expect("one that is seen");
    assert!(near.contains(&format!("shot-{}", top - 1)), "{near:?}");
    assert!(near.iter().all(|id| place(id) + 2 >= top), "{near:?}");
    // And no more of them than eight, however long nobody scrolls.
    for _ in 0..12 {
        served(&mut runtime);
    }
    let near = pictures_asked(&runtime).split_off(before + first.len());
    assert_eq!(near.len(), 8.min(12 - first.len()), "{near:?}");

    // Each once, as somebody scrolls to it.
    let scroll = |runtime: &mut Runtime<App>, by: f32| {
        for _ in 0..20 {
            runtime.wheel(800.0, 450.0, by);
            settle(runtime);
            served(runtime);
        }
    };
    scroll(&mut runtime, 200.0);
    let mut all = pictures_asked(&runtime).split_off(before);
    assert_eq!(all.len(), 12, "{all:?}");
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 12);

    let asked = pictures_asked(&runtime).len();
    show_pictures(&mut runtime, &sent, false);
    assert!(main_of(&runtime).sent_pictures().is_empty());
    show_pictures(&mut runtime, &sent, true);
    // It opens where it was left, at its start: what is there is here, and the eight below.
    for _ in 0..12 {
        served(&mut runtime);
    }
    let here = |runtime: &Runtime<App>| {
        let all = main_of(runtime).sent_pictures().iter();
        let ready = all.filter(|(_, one)| matches!(one, Loaded::Ready(_)));
        let mut here: Vec<usize> = ready.map(|(id, _)| place(id)).collect();
        here.sort_unstable();
        here
    };
    let near = here(&runtime);
    assert_eq!(near, (0..near.len()).collect::<Vec<_>>());
    assert!((9..12).contains(&near.len()), "{near:?}");
    scroll(&mut runtime, -200.0);
    assert_eq!(here(&runtime), (0..12).collect::<Vec<_>>());
    assert_eq!(pictures_asked(&runtime).len(), asked);
}

#[test]
fn a_link_to_a_file_opens_it_in_the_panel_and_a_page_does_not() {
    let mut runtime = scene("file-open");
    assert!(runtime.find("file-head").is_some());
    let main = main_of(&runtime);
    assert!(matches!(
        main.opened_file("src/signal.rs"),
        Some(Opened::Ready { .. })
    ));
    assert_eq!(main.opened_line("src/signal.rs"), Some(3));
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(!main.open_link("https://example.com/a.rs"));
    main.close_surface("file:src/signal.rs");
    assert!(main.opened_file("src/signal.rs").is_none());
}

#[test]
fn a_run_is_sent_again_only_once_the_thread_has_the_access_that_was_chosen() {
    let lost = || Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    };
    for (to_access, to_message, notice) in [
        (Err(lost()), None, "Not sent. The connection broke."),
        (
            Ok(json!({})),
            Some(Err(lost())),
            "It is not known whether the message was sent. The connection broke. Look at the \
             thread before you send it again.",
        ),
    ] {
        let mut runtime = scene("run-failed");
        let main = runtime.state.main_mut().expect("the main screen");
        main.choose_access("approval-required");
        wait_out_a_double_click(&mut runtime);
        let sent = actions(&runtime).len();
        click(&mut runtime, "retry");
        let answer_last = |runtime: &mut Runtime<App>, answer: Result<_, Refusal>| {
            let Some(&Action::Call { number, .. }) = actions(runtime).last() else {
                panic!("a call");
            };
            let main = runtime.state.main_mut().expect("the main screen");
            main.heard(Event::Answered { number, answer });
            settle(runtime);
        };
        let kinds = |runtime: &Runtime<App>| {
            let all = actions(runtime)[sent..].iter().map(|action| match action {
                Action::Call { call, .. } => call.payload["type"].as_str().map(str::to_owned),
                _ => None,
            });
            all.collect::<Vec<_>>()
        };
        let access = Some("thread.runtime-mode.set".to_owned());
        assert_eq!(kinds(&runtime), std::slice::from_ref(&access));
        answer_last(&mut runtime, to_access);
        if let Some(to_message) = to_message {
            let message = Some("message.dispatch".to_owned());
            assert_eq!(kinds(&runtime), [access, message]);
            answer_last(&mut runtime, to_message);
        } else {
            assert_eq!(kinds(&runtime).len(), 1);
        }
        assert_eq!(main_of(&runtime).notice.as_deref(), Some(notice));
    }
}

#[test]
fn a_fold_is_pressed_by_its_words_not_by_the_room_beside_them() {
    let mut runtime = scene("tools");
    let rows = |runtime: &Runtime<App>| main_of(runtime).rows.len();
    let open = rows(&runtime);
    let [x, y, width, height] = keyed(&runtime, "fold").rect;
    let [beside, middle] = [x + width + 100.0, y + height / 2.0];
    runtime.pointer_down(beside, middle);
    runtime.pointer_up(beside, middle);
    settle(&mut runtime);
    assert_eq!(rows(&runtime), open, "nothing beside the words is pressed");
    click(&mut runtime, "fold");
    assert!(rows(&runtime) < open);
}
