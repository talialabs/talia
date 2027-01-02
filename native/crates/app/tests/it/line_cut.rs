//! The line to the server is cut and comes back. Nobody did anything to the thread, so what is read
//! in it stays where it is, in each frame: when the line goes, when the notice of it comes two
//! seconds later, and when the line is back.

use std::collections::BTreeMap;
use std::sync::Arc;

use rune::{ElementInfo, PhysicalKeyCode, Runtime};
use serde_json::json;
use talia_native::app::pill::About;
use talia_native::app::pill_notices::Over;
use talia_native::app::{App, Main};
use talia_native_client::Action;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::answer_keys::stroke;
use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::send_flow::{aside_says, keyed, newest, time_goes_on, turn_runs, type_in};
use crate::window::{actions, main_of};
use crate::{FRAME, SIZE, goes_on, later, scene_in, settle};

const NARROW: (f32, f32) = (400.0, 860.0);

/// Where everything stands that is drawn of the conversations, by its path. Of what has no key the
/// path says only which it is of its neighbours, and a line that comes takes the place of another.
type Places = BTreeMap<String, (String, [f32; 2])>;

fn places(runtime: &Runtime<App>) -> Places {
    let said = |one: &ElementInfo| {
        let words = one.text.as_deref()?;
        let read = one.path.contains("timeline") && !one.exiting && one.visible[3] > 0.0;
        read.then(|| (words.to_owned(), [one.rect[0], one.rect[1]]))
    };
    let all = runtime.elements();
    { all.iter() }
        .filter_map(|one| Some((one.path.to_string(), said(one)?)))
        .collect()
}

/// What is there and is not where it was, or is gone, or has come.
fn moved(before: &Places, now: &Places) -> Vec<String> {
    let near = |a: [f32; 2], b: [f32; 2]| { a.iter().zip(b) }.all(|(a, b)| (a - b).abs() < 0.5);
    let gone = before.iter().filter_map(|(path, (words, was))| {
        let is = now.get(path).map(|(_, is)| *is);
        let stays = is.is_some_and(|is| near(*was, is));
        (!stays).then(|| format!("{words:?} from {was:?} to {is:?}"))
    });
    let come = { now.iter() }.filter(|(path, _)| !before.contains_key(*path));
    gone.chain(come.map(|(_, (words, at))| format!("{words:?} came to {at:?}")))
        .collect()
}

fn connects(main: &mut Main, is: bool) {
    let mut view = main.view.clone();
    view.connection = match is {
        true => Connection::Connected { failures: 0 },
        false => Connection::Waiting {
            failures: 1,
            reason: "The server did not answer".into(),
        },
    };
    main.show_at_once(view);
}

fn line(runtime: &mut Runtime<App>, is: bool) {
    runtime.update(|app, _| connects(app.main_mut().expect("paired"), is));
}

fn stays(runtime: &mut Runtime<App>, before: &Places, what: &str) {
    for at in 0..40 {
        time_goes_on(runtime);
        runtime.frame(FRAME);
        let moved = moved(before, &places(runtime));
        assert!(moved.is_empty(), "{what}, frame {at}: {moved:#?}");
    }
}

fn says_away(main: &Main) -> bool {
    main.pill_face(goes_on())
        .is_some_and(|face| face.about == About::Notice(Over::Away))
}

/// Cuts the line, waits for the notice and gives the line back. `cut` says which.
fn goes_and_comes(
    runtime: &mut Runtime<App>,
    what: &str,
    cut: impl Fn(&mut Runtime<App>, bool),
) -> Places {
    // What the first poll brings is there before.
    time_goes_on(runtime);
    settle(runtime);
    let before = places(runtime);
    assert!(before.len() > 2, "{what}: {before:#?}");
    cut(runtime, false);
    stays(runtime, &before, &format!("{what}: cut"));
    later(2.5);
    stays(runtime, &before, &format!("{what}: the notice"));
    cut(runtime, true);
    stays(runtime, &before, &format!("{what}: back"));
    before
}

/// An approval and a question that wait, with the answer before them, and a turn that writes.
#[test]
fn a_turn_stays_where_it_is() {
    for (scene, size) in [
        ("approval", SIZE),
        ("approval-dark", SIZE),
        ("approval", NARROW),
        ("question", SIZE),
        ("question", NARROW),
        ("scroll-writes", SIZE),
        ("scroll-writes", NARROW),
    ] {
        let mut runtime = scene_in(scene, size, goes_on);
        goes_and_comes(&mut runtime, &format!("{scene} {size:?}"), line);
        let places = places(&runtime);
        let working = places.values().any(|(words, _)| words == "Working");
        assert!(!working, "{scene}: {places:#?}");
    }
}

/// At rest the pill is not there, and the notice brings it: over the end, which does not move.
#[test]
fn a_thread_at_rest_stays_where_it_is() {
    for (scene, size) in [
        ("scroll", SIZE),
        ("scroll", NARROW),
        ("scroll-dark", SIZE),
        ("scroll-panes", SIZE),
    ] {
        let what = format!("{scene} {size:?}");
        let mut runtime = scene_in(scene, size, goes_on);
        goes_and_comes(&mut runtime, &what, |runtime, is| {
            // It was cut for longer than a moment, and the notice was there.
            assert!(!is || says_away(main_of(runtime)), "{what}");
            // For the one who reads it is still the end.
            assert!(!main_of(runtime).navigate.away, "{what}");
            line(runtime, is);
        });
        assert!(!main_of(&runtime).navigate.away, "{what}");
    }
}

/// With the line back it follows its end as before.
#[test]
fn what_comes_after_the_line_is_back_is_in_sight() {
    let mut runtime = scene_in("scroll", SIZE, goes_on);
    goes_and_comes(&mut runtime, "scroll", line);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items: Vec<Arc<Item>> = thread.items.to_vec();
        let last = { items.iter().rev() }.find(|one| matches!(one.kind, Kind::Assistant { .. }));
        let mut next = Item::clone(last.expect("an answer"));
        next.id = "comes-later".to_owned();
        next.kind = Kind::Assistant {
            text: "And the door is shut.".to_owned(),
            streaming: false,
        };
        items.push(Arc::new(next));
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let all = places(&runtime);
    let comes = all
        .values()
        .any(|(words, _)| words.contains("door is shut"));
    assert!(comes, "{all:#?}");
    assert!(!main_of(&runtime).navigate.away);
}

/// A line that is back in a moment is not spoken of: the pill does not blink, and Stop keeps its
/// place without taking a press.
#[test]
fn a_short_cut_is_not_seen() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    runtime.click("message");
    type_in(&mut runtime, "And the door?");
    settle(&mut runtime);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    runtime.frame(FRAME);
    let message = newest(&runtime);
    turn_runs(&mut runtime, &message);
    settle(&mut runtime);
    let works = |runtime: &Runtime<App>| {
        let face = main_of(runtime).pill_face(goes_on());
        face.is_some_and(|face| face.about == About::Work && face.since.is_some())
    };
    let stop = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        keyed(&all, "stop").first().map(|one| one.rect)
    };
    let before = stop(&runtime);
    assert!(works(&runtime) && before.is_some());
    let mut stood = None;
    for is in [false, true] {
        line(&mut runtime, is);
        for at in 0..30 {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
            assert!(works(&runtime), "{is}, frame {at}");
            assert_eq!(stop(&runtime), before, "{is}, frame {at}");
            // Nobody knows that it works on meanwhile.
            let told = main_of(&runtime).counted_at(goes_on());
            if is {
                assert_eq!(told, goes_on(), "frame {at}");
            } else {
                assert_eq!(*stood.get_or_insert(told), told, "frame {at}");
            }
        }
    }
    // For longer nobody knows whether it works.
    line(&mut runtime, false);
    time_goes_on(&mut runtime);
    later(2.5);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    assert!(says_away(main_of(&runtime)) && main_of(&runtime).work_face(goes_on()).is_none());
}

/// Escape does what the button does: nothing while the line is cut, in the thread and in a side chat.
#[test]
fn no_key_stops_a_turn_without_the_line() {
    let stops = |runtime: &Runtime<App>| {
        let asks = |action: &&Action| match action {
            Action::Call { call, .. } => call.payload["type"] == "thread.stop",
            _ => false,
        };
        actions(runtime).iter().filter(asks).count()
    };
    for aside in [false, true] {
        let mut runtime = scene_in("tools", SIZE, goes_on);
        let (field, button) = match aside {
            false => ("message".to_owned(), "stop"),
            true => (format!("side-field-{ASIDE}"), "side-stop"),
        };
        if aside {
            open_aside(&mut runtime);
            aside_says(&mut runtime, 100, &[], &json!([]));
            settle(&mut runtime);
        }
        runtime.click(&field);
        type_in(&mut runtime, "And the door?");
        settle(&mut runtime);
        runtime.key(rune::KeyEvent::from(rune::Key::Enter));
        settle(&mut runtime);
        if aside {
            let theirs = json!({"messageId": "theirs", "createdBy": "user", "runId": "run",
                "inputIntent": "turn_start", "text": "Count the gulls", "attachments": [],
                "status": "completed"});
            let runs = json!([{"id": "run", "status": "running",
                "startedAt": "2026-12-21T11:58:00.000Z"}]);
            let theirs = item("theirs", "user_message", theirs);
            aside_says(&mut runtime, 101, &[theirs], &runs);
        } else {
            let message = newest(&runtime);
            turn_runs(&mut runtime, &message);
        }
        settle(&mut runtime);
        for (is, expected) in [(false, 0), (true, 1)] {
            line(&mut runtime, is);
            settle(&mut runtime);
            assert_eq!(
                keyed(&runtime.elements(), button).len(),
                1,
                "{button}, {is}"
            );
            stroke(&mut runtime, PhysicalKeyCode::Escape, false);
            assert_eq!(stops(&runtime), expected, "{button}, {is}");
        }
    }
}

/// A side chat has no pill: its line stays, and its time stands.
#[test]
fn the_line_of_a_side_chat_stays() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    open_aside(&mut runtime);
    aside_says(&mut runtime, 100, &[], &json!([]));
    settle(&mut runtime);
    runtime.click(&format!("side-field-{ASIDE}"));
    type_in(&mut runtime, "And the door?");
    settle(&mut runtime);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    let shown = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let mut own = { all.iter() }.filter(|one| {
            one.text
                .as_deref()
                .is_some_and(|it| it.starts_with("Working"))
                && one.path.contains(ASIDE)
                && !one.exiting
        });
        own.next()
            .map(|one| (one.text.clone(), [one.rect[0], one.rect[1]]))
    };
    let says = |runtime: &Runtime<App>| shown(runtime).and_then(|(words, _)| words);
    let line_of = |runtime: &Runtime<App>| shown(runtime).map(|(_, at)| at);
    // A scene has no server that is watched for the time, so the window is told of it.
    let goes_by = |runtime: &mut Runtime<App>| {
        time_goes_on(runtime);
        runtime.update(|app, _| app.now = app.time());
    };
    let before = line_of(&runtime);
    assert!(before.is_some());
    for is in [false, true] {
        line(&mut runtime, is);
        for at in 0..10 {
            goes_by(&mut runtime);
            runtime.frame(FRAME);
            assert_eq!(line_of(&runtime), before, "{is}, frame {at}");
        }
        let told = says(&runtime);
        later(3.0);
        for _ in 0..3 {
            goes_by(&mut runtime);
            runtime.frame(FRAME);
        }
        assert_eq!(says(&runtime) != told, is, "{told:?}");
    }
}

/// What is asked stays under the hand when the notice comes: that stands over it. Where there is no
/// room for both, it is under it, and what is asked can still be seen.
#[test]
fn what_is_asked_stays_when_the_notice_comes() {
    for (scene, key) in [("approval", "approve"), ("question", "choices")] {
        for size in [SIZE, NARROW] {
            let mut runtime = scene_in(scene, size, goes_on);
            time_goes_on(&mut runtime);
            settle(&mut runtime);
            let place = |runtime: &Runtime<App>, key: &str| {
                let all = runtime.elements();
                keyed(&all, key).first().map(|one| one.rect)
            };
            let before = place(&runtime, key).expect("what is asked");
            for is in [false, true] {
                line(&mut runtime, is);
                // The two seconds count from the first poll that hears of it.
                time_goes_on(&mut runtime);
                later(2.5);
                for at in 0..40 {
                    time_goes_on(&mut runtime);
                    runtime.frame(FRAME);
                    let now = place(&runtime, key).expect("what is asked");
                    let near = { now.iter().zip(before) }.all(|(now, was)| (now - was).abs() < 0.5);
                    assert!(
                        near,
                        "{scene} {size:?} {is}, frame {at}: {before:?} to {now:?}"
                    );
                }
                let notice = place(&runtime, "connection");
                assert_eq!(notice.is_some(), !is, "{scene} {size:?}");
                assert!(notice.is_none_or(|notice| notice[1] < before[1]));
            }
        }
    }
    let mut runtime = scene_in("approval", (SIZE.0, 330.0), goes_on);
    line(&mut runtime, false);
    time_goes_on(&mut runtime);
    later(2.5);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    let all = runtime.elements();
    let [approve, notice] = ["approve", "connection"].map(|key| keyed(&all, key)[0].clone());
    assert!(approve.visible[3] > 20.0 && notice.rect[1] > approve.rect[1]);
}

/// The server of another machine is cut, whose thread waits for an approval beside one of this one.
#[test]
fn another_machine_moves_nothing_either() {
    let mut runtime = scene_in("two-servers", SIZE, goes_on);
    goes_and_comes(&mut runtime, "two servers", |runtime, is| {
        runtime.update(|app, _| {
            assert_eq!(app.main().expect("one").environment, "Desk");
            connects(app.screen_of_mut("env-tower").expect("beside it"), is);
        });
    });
}
