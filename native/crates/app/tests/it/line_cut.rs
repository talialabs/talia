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
use talia_native::navigate_view;
use talia_native_client::Action;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::answer_keys::stroke;
use crate::double_press::{middle, press};
use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::panes::main_mut;
use crate::requests::ANSWER;
use crate::send_flow::{aside_says, keyed, newest, time_goes_on, turn_runs, type_in};
use crate::window::{actions, main_of, toasted};
use crate::{FRAME, SIZE, goes_on, later, scene_in, settle, stands};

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

pub(crate) fn connects(main: &mut Main, is: bool) {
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

/// Cuts the line for longer than a moment and gives it back, and has each frame hold still what
/// `of` says. `meanwhile` looks at the window while the notice is there.
fn holds_still(
    runtime: &mut Runtime<App>,
    what: &str,
    of: impl Fn(&Runtime<App>) -> Places,
    meanwhile: impl Fn(&Runtime<App>),
) {
    time_goes_on(runtime);
    settle(runtime);
    let before = of(runtime);
    assert!(before.len() > 2, "{what}: {before:#?}");
    for (is, wait, when) in [
        (false, 0.0, "cut"),
        (false, 2.5, "the notice"),
        (true, 0.0, "back"),
    ] {
        line(runtime, is);
        // The two seconds count from the first poll that hears of it.
        time_goes_on(runtime);
        later(wait);
        for at in 0..40 {
            time_goes_on(runtime);
            runtime.frame(FRAME);
            let moved = moved(&before, &of(runtime));
            assert!(moved.is_empty(), "{what}: {when}, frame {at}: {moved:#?}");
        }
        if wait > 0.0 {
            meanwhile(runtime);
        }
    }
}

/// What has a name or words on the panel, but for the pill.
fn on_the_page(runtime: &Runtime<App>) -> Places {
    let all = runtime.elements();
    let seen = { all.iter() }.filter(|one| {
        let on = one.path.contains("/panel/") && !one.path.contains("/pill-place");
        // What is only read aloud comes and goes.
        on && !one.exiting && one.rect[3] > 1.0
    });
    let named = seen.filter_map(|one| {
        let words = one.text.as_ref().or(one.label.as_ref())?;
        Some((
            one.path.to_string(),
            (words.clone(), [one.rect[0], one.rect[1]]),
        ))
    });
    named.collect()
}

fn place_of(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let all = runtime.elements();
    let found = { keyed(&all, key).into_iter() }.find(|one| !one.exiting);
    found.map(|one| one.rect)
}

/// The notice stands over the heading of a new thread: that, the field and all buttons stay, also
/// the way to start without a project, which cannot be pressed then.
#[test]
fn the_page_of_a_new_thread_stays_where_it_is() {
    for (scene, size) in [
        ("new-thread", SIZE),
        ("new-thread-dark", SIZE),
        ("new-thread", NARROW),
    ] {
        for without in [false, true] {
            let what = format!("{scene} {size:?}, without a project: {without}");
            let mut runtime = scene_in(scene, size, goes_on);
            if without {
                let config = json!({"scratchWorkspaceRoot": "/home/keeper/scratch",
                    "settings": {"defaultThreadEnvMode": "worktree"}});
                main_mut(&mut runtime).set_config(&config);
                settle(&mut runtime);
                assert!(runtime.find("no-project").is_some(), "{what}");
            }
            holds_still(&mut runtime, &what, on_the_page, |runtime| {
                let [notice, heading] = ["connection", "draft-heading"]
                    .map(|key| place_of(runtime, key).unwrap_or_else(|| panic!("{what}: {key}")));
                assert!(notice[1] + notice[3] <= heading[1], "{what}");
                assert!(notice[1] > 0.0, "{what}: {notice:?}");
                let all = runtime.elements();
                let off = keyed(&all, "no-project").iter().all(|one| one.disabled);
                assert!(off, "{what}");
            });
        }
    }
}

/// The parts of what is asked: its words, and what is pressed.
fn asked_parts(runtime: &Runtime<App>) -> Places {
    let all = runtime.elements();
    let parts = [
        "/approval/",
        "/question/",
        "/action-told",
        "/action-ends/",
        "/action-line",
    ];
    let of = |one: &&ElementInfo| {
        let on = parts.iter().any(|part| one.path.contains(part));
        on && !one.exiting && one.rect[3] > 0.0
    };
    { all.iter().filter(of) }
        .filter_map(|one| {
            let words = one.text.as_ref().or(one.label.as_ref())?;
            let at = [one.rect[0], one.rect[1]];
            Some((one.path.to_string(), (words.clone(), at)))
        })
        .collect()
}

/// Something the user has to do stands as still as an approval and a question do, in a low pane too:
/// where there is no room for the notice, it takes none.
#[test]
fn what_is_asked_stays_in_a_low_pane_too() {
    for (scene, button) in [
        ("action-open", "action-done"),
        ("action-open-light", "action-done"),
        ("action-plain-open", "action-done"),
        ("approval", "approve"),
        ("question", "choices"),
    ] {
        for size in [SIZE, NARROW, (SIZE.0, 470.0), (SIZE.0, 330.0)] {
            let what = format!("{scene} {size:?}");
            let mut runtime = scene_in(scene, size, goes_on);
            stands(&mut runtime);
            let before = place_of(&runtime, button);
            assert!(before.is_some(), "{what}");
            holds_still(&mut runtime, &what, asked_parts, |runtime| {
                let notice = place_of(runtime, "connection").expect("the notice");
                let over = runtime.find("pill-away").is_some();
                assert!(over || size.1 < 500.0, "{what}");
                let button = place_of(runtime, button).expect("the button");
                assert!(!over || notice[1] < button[1], "{what}");
                // Without room for the notice the line of the pill has its sign, and says why.
                let all = runtime.elements();
                let help = keyed(&all, "pill-line")[0].help.clone().unwrap_or_default();
                assert_eq!(!over, help.contains("is reconnecting"), "{what}: {help}");
            });
        }
    }
}

/// How many answers of each kind have left: to an approval, to a question, and messages.
fn answers(runtime: &Runtime<App>) -> [usize; 3] {
    let count = |is: fn(&Action) -> bool| actions(runtime).iter().filter(|one| is(one)).count();
    [
        count(|one| matches!(one, Action::Decide { .. })),
        count(|one| matches!(one, Action::Answer { .. } | Action::Dismiss { .. })),
        count(|one| matches!(one, Action::Send { .. })),
    ]
}

fn is_off(runtime: &Runtime<App>, key: &str) -> bool {
    let all = runtime.elements();
    let found = keyed(&all, key);
    assert!(!found.is_empty(), "no {key}");
    found.iter().all(|one| one.disabled)
}

const WHY: &str = "Reconnecting to the environment. Try again once it is connected.";

/// Approve and Decline are greyed while the line is cut. A press and the keys send nothing, and a
/// key says why. With the line back one press answers, once.
#[test]
fn an_approval_is_answered_once_the_line_is_back() {
    for key in [
        None,
        Some(PhysicalKeyCode::Enter),
        Some(PhysicalKeyCode::Escape),
    ] {
        let mut runtime = scene_in("approval", SIZE, goes_on);
        runtime.state.bare_keys_approve = true;
        stands(&mut runtime);
        let press = |runtime: &mut Runtime<App>| {
            match key {
                Some(key) => stroke(runtime, key, false),
                None => runtime.click("approve"),
            }
            settle(runtime);
        };
        line(&mut runtime, false);
        settle(&mut runtime);
        assert!(is_off(&runtime, "approve") && is_off(&runtime, "decline"));
        let all = runtime.elements();
        for one in ["approve", "decline"] {
            assert_eq!(keyed(&all, one)[0].help.as_deref(), Some(WHY), "{one}");
        }
        press(&mut runtime);
        assert_eq!(answers(&runtime), [0; 3], "{key:?}");
        let said = toasted(&runtime).map(|(title, _)| title);
        assert_eq!(said.as_deref(), key.map(|_| WHY), "{key:?}");
        line(&mut runtime, true);
        settle(&mut runtime);
        stands(&mut runtime);
        assert!(!is_off(&runtime, "approve"));
        press(&mut runtime);
        press(&mut runtime);
        assert_eq!(answers(&runtime), [1, 0, 0], "{key:?}");
    }
}

/// Words in the message field would decline the approval. While the line is cut they stay there, the
/// approval is as it was and where it was, and the press says why.
#[test]
fn words_decline_nothing_while_the_line_is_cut() {
    let mut runtime = scene_in("approval", SIZE, goes_on);
    runtime.click("message");
    type_in(&mut runtime, "Not that one");
    line(&mut runtime, false);
    stands(&mut runtime);
    let before = asked_parts(&runtime);
    stroke(&mut runtime, PhysicalKeyCode::Enter, false);
    assert_eq!(answers(&runtime), [0; 3]);
    assert_eq!(main_of(&runtime).draft.text, "Not that one");
    let said = toasted(&runtime).map(|(title, _)| title);
    assert_eq!(said.as_deref(), Some(WHY));
    let moved = moved(&before, &asked_parts(&runtime));
    assert!(moved.is_empty(), "{moved:#?}");
    line(&mut runtime, true);
    stands(&mut runtime);
    stroke(&mut runtime, PhysicalKeyCode::Enter, false);
    assert_eq!(answers(&runtime)[0], 1);
    assert_eq!(main_of(&runtime).draft.text, "");
}

/// The other answers are in a menu, which can be open as the line is cut. The button that opens it
/// stays the same element, so that it keeps the keyboard.
#[test]
fn the_menu_of_other_answers_says_why_they_wait() {
    let mut runtime = scene_in("approval", SIZE, goes_on);
    stands(&mut runtime);
    let more = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        keyed(&all, "more")[0].path.to_string()
    };
    let button = more(&runtime);
    runtime.click("more");
    settle(&mut runtime);
    line(&mut runtime, false);
    settle(&mut runtime);
    assert_eq!(more(&runtime), button);
    let options = |runtime: &Runtime<App>| -> Vec<ElementInfo> {
        let all = runtime.elements().into_iter();
        let is = |one: &ElementInfo| {
            let key = one.key.as_deref();
            !one.exiting && key.is_some_and(|key| key.starts_with("option:"))
        };
        all.filter(is).collect()
    };
    let shown = options(&runtime);
    assert!(!shown.is_empty(), "the menu is open");
    for one in &shown {
        assert!(one.disabled && one.help.as_deref() == Some(WHY), "{one:?}");
    }
    runtime.click(&shown[0].path);
    settle(&mut runtime);
    assert_eq!(answers(&runtime), [0; 3]);
    line(&mut runtime, true);
    settle(&mut runtime);
    assert!(options(&runtime).iter().all(|one| !one.disabled));
}

/// Each server has a line of its own: what the other one asks in the pane beside can be answered.
#[test]
fn only_what_the_cut_server_asks_is_greyed() {
    let mut runtime = scene_in("two-servers", SIZE, goes_on);
    settle(&mut runtime);
    let cut = |runtime: &mut Runtime<App>, server: Option<&str>, is: bool| {
        runtime.update(|app, _| {
            let main = match server {
                Some(server) => app.screen_of_mut(server),
                None => app.main_mut(),
            };
            connects(main.expect("a server"), is);
        });
        settle(runtime);
    };
    assert!(!is_off(&runtime, "approve"));
    cut(&mut runtime, None, false);
    assert!(!is_off(&runtime, "approve"));
    cut(&mut runtime, None, true);
    cut(&mut runtime, Some("env-tower"), false);
    assert!(is_off(&runtime, "approve"));
}

/// The conversation of a subagent says it in its header.
#[test]
fn a_subagent_beside_says_that_the_line_is_cut() {
    let mut runtime = scene_in("subagent-beside", NARROW, goes_on);
    settle(&mut runtime);
    assert!(runtime.find("side-away").is_none());
    line(&mut runtime, false);
    time_goes_on(&mut runtime);
    later(2.5);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    assert!(runtime.find("side-away").is_some());
}

/// In a narrow pane the line of the notice wraps. Opened over the heading of a new thread it still
/// begins within the pane, and the heading stays.
#[test]
fn the_opened_notice_of_a_new_thread_begins_within_a_narrow_pane() {
    for height in [860.0, 660.0] {
        let mut runtime = scene_in("new-thread", (NARROW.0, height), goes_on);
        time_goes_on(&mut runtime);
        settle(&mut runtime);
        let heading = place_of(&runtime, "draft-heading").expect("the heading");
        line(&mut runtime, false);
        time_goes_on(&mut runtime);
        later(2.5);
        time_goes_on(&mut runtime);
        settle(&mut runtime);
        runtime.click("pill-line");
        settle(&mut runtime);
        for details in [false, true] {
            if details {
                runtime.click("connection-details");
                settle(&mut runtime);
            }
            let pane = place_of(&runtime, "above").expect("the room over the field");
            let opened = place_of(&runtime, "pill-more").expect("the opened notice");
            assert!(opened[1] >= pane[1], "{height}: {opened:?} in {pane:?}");
        }
        assert_eq!(place_of(&runtime, "draft-heading"), Some(heading));
    }
}

/// What a question is answered with can be chosen and written while the line is cut. It goes when the
/// button is pressed after that, once.
#[test]
fn an_answer_waits_for_the_line() {
    let mut runtime = scene_in("question", SIZE, goes_on);
    stands(&mut runtime);
    line(&mut runtime, false);
    settle(&mut runtime);
    // The first of two questions: a choice only leads to the next.
    runtime.click("choice:1");
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("paired").advance());
    settle(&mut runtime);
    stands(&mut runtime);
    assert_eq!(main_of(&runtime).ask().map(|ask| ask.index), Some(1));
    runtime.click("choice:0");
    settle(&mut runtime);
    assert!(is_off(&runtime, "answer"));
    runtime.click("answer");
    settle(&mut runtime);
    assert_eq!(answers(&runtime), [0; 3]);
    runtime.update(|app, _| app.main_mut().expect("paired").advance());
    settle(&mut runtime);
    assert_eq!(answers(&runtime), [0; 3]);
    let said = toasted(&runtime).map(|(title, _)| title);
    assert_eq!(said.as_deref(), Some(WHY));
    line(&mut runtime, true);
    settle(&mut runtime);
    stands(&mut runtime);
    assert!(!is_off(&runtime, "answer"));
    runtime.click("answer");
    settle(&mut runtime);
    runtime.click("answer");
    settle(&mut runtime);
    assert_eq!(answers(&runtime), [0, 1, 0]);
}

/// "Done" and what is written beside it likewise. The words stay in their field.
#[test]
fn done_waits_for_the_line() {
    let mut runtime = scene_in("action-open", SIZE, goes_on);
    stands(&mut runtime);
    runtime.click(ANSWER);
    type_in(&mut runtime, "It is moved");
    line(&mut runtime, false);
    settle(&mut runtime);
    assert!(is_off(&runtime, "action-done") && is_off(&runtime, "answer"));
    for key in ["action-done", "answer"] {
        runtime.click(key);
        settle(&mut runtime);
    }
    runtime.click(ANSWER);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert_eq!(answers(&runtime), [0; 3]);
    assert_eq!(main_of(&runtime).answer_field.text, "It is moved");
    line(&mut runtime, true);
    settle(&mut runtime);
    stands(&mut runtime);
    assert!(!is_off(&runtime, "action-done"));
    runtime.click("action-done");
    settle(&mut runtime);
    assert_eq!(answers(&runtime), [0, 0, 1]);
}

/// In a narrow window a side chat lies over the thread and its notice: it says itself that there is
/// no connection, in a line that is there already.
#[test]
fn a_side_chat_says_that_the_line_is_cut() {
    for size in [NARROW, SIZE] {
        let mut runtime = scene_in("tools", size, goes_on);
        open_aside(&mut runtime);
        aside_says(&mut runtime, 100, &[], &json!([]));
        settle(&mut runtime);
        let of = |runtime: &Runtime<App>| {
            let all = runtime.elements();
            let chat = { all.iter() }.filter(|one| {
                let told = one.path.contains("side-away");
                one.path.contains("side-pane-") && !told && !one.exiting && one.rect[3] > 0.0
            });
            let named = chat.filter_map(|one| {
                let words = one.text.as_ref().or(one.label.as_ref())?;
                let at = [one.rect[0], one.rect[1]];
                Some((one.path.to_string(), (words.clone(), at)))
            });
            named.collect::<Places>()
        };
        assert!(runtime.find("side-away").is_none());
        holds_still(&mut runtime, &format!("{size:?}"), of, |runtime| {
            let all = runtime.elements();
            let told = { all.iter() }.find(|one| {
                one.path.contains("side-away") && one.text.as_deref() == Some("Reconnecting")
            });
            let told = told.expect("it says so");
            assert!(told.visible[2] > 20.0, "{size:?}: {:?}", told.visible);
        });
        assert!(runtime.find("side-away").is_none());
    }
}

/// The notice is there over a thread at rest.
fn with_the_notice() -> Runtime<App> {
    with_the_notice_in("scroll", SIZE)
}

fn with_the_notice_in(scene: &str, size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in(scene, size, goes_on);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    line(&mut runtime, false);
    time_goes_on(&mut runtime);
    later(2.5);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    // What waits for an answer stands in front of the notice.
    let main = main_of(&runtime);
    assert_eq!(says_away(main), main.pill_ask().is_none(), "{scene}");
    runtime
}

/// A press as a hand does it, which moves nothing. `Runtime::click` brings a conversation that
/// follows its end there first, also one whose reader was left above it.
fn pressed_in_place(runtime: &mut Runtime<App>, key: &str, before: &Places, what: &str) {
    let [x, y] = middle(place_of(runtime, key).unwrap_or_else(|| panic!("{what}: no {key}")));
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    stays(runtime, before, what);
}

/// Who scrolls to the very end while the notice is there keeps the room that came with it, until
/// they scroll away from it.
#[test]
fn the_very_end_stays_when_the_notice_goes() {
    let mut runtime = with_the_notice();
    to_the_very_end(&mut runtime, SIZE);
    let before = places(&runtime);
    let room = place_of(&runtime, "timeline-end").expect("the room")[3];
    assert!(room >= 36.0);
    line(&mut runtime, true);
    stays(&mut runtime, &before, "back at the very end");
    runtime.wheel(SIZE.0 / 2.0, SIZE.1 / 2.0, 400.0);
    settle(&mut runtime);
    to_the_very_end(&mut runtime, SIZE);
    // The room is gone: the end is lower in the window by it.
    let low = |places: &Places| {
        let all = places.values().map(|(_, at)| at[1]);
        all.fold(0.0_f32, f32::max)
    };
    let (was, now) = (low(&before), low(&places(&runtime)));
    assert!((now - was - room).abs() < 1.0, "{was} to {now}");
}

fn to_the_very_end(runtime: &mut Runtime<App>, size: (f32, f32)) {
    for _ in 0..3 {
        runtime.wheel(size.0 / 2.0, size.1 / 3.0, -100_000.0);
        settle(runtime);
    }
}

/// Where the last words of the conversation end, and where what stands over the field begins.
fn end_and_pill(runtime: &Runtime<App>) -> (f32, f32) {
    let all = runtime.elements();
    let words = { all.iter() }.filter(|one| {
        let read = one.path.contains("timeline") && !one.exiting && one.rect[3] > 0.0;
        read && one.text.is_some()
    });
    let low = words.map(|one| one.rect[1] + one.rect[3]);
    let pill = { all.iter() }.find(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("pill:") && key.contains("-face-") && !one.exiting
    });
    let pill = pill.expect("the pill").rect[1];
    (low.fold(f32::MIN, f32::max), pill)
}

/// In a narrow window the notice is some lines high, and opened it is higher still. All of the
/// conversation can be scrolled out from under it, and nothing of it moves by itself: as the notice
/// comes, is opened and closed, and goes.
#[test]
fn all_can_be_read_over_the_notice() {
    for (scene, size) in [
        ("scroll", NARROW),
        ("scroll-dark", NARROW),
        ("scroll", SIZE),
        ("scroll-writes", NARROW),
        ("approval", NARROW),
    ] {
        let what = format!("{scene} {size:?}");
        let mut runtime = with_the_notice_in(scene, size);
        to_the_very_end(&mut runtime, size);
        let (end, pill) = end_and_pill(&runtime);
        assert!(end <= pill + 0.5, "{what}: {end} under {pill}");
        let before = places(&runtime);
        line(&mut runtime, true);
        stays(&mut runtime, &before, &format!("{what}: back"));
    }
}

/// The same for the opened notice, for one who stands at the very end and one who has not moved.
#[test]
fn the_opened_notice_moves_nothing_either() {
    for (size, goes) in [(NARROW, false), (NARROW, true), (SIZE, false), (SIZE, true)] {
        let what = format!("{size:?}, at the very end: {goes}");
        let mut runtime = with_the_notice_in("scroll", size);
        if goes {
            to_the_very_end(&mut runtime, size);
        }
        let before = places(&runtime);
        for (key, then) in [
            ("pill-line", "opened"),
            ("connection-details", "with details"),
            ("pill-line", "closed"),
        ] {
            pressed_in_place(&mut runtime, key, &before, &format!("{what}: {then}"));
        }
        runtime.click("pill-line");
        settle(&mut runtime);
        to_the_very_end(&mut runtime, size);
        let (end, pill) = end_and_pill(&runtime);
        assert!(end <= pill + 0.5, "{what}: {end} under {pill}");
        let before = places(&runtime);
        line(&mut runtime, true);
        stays(&mut runtime, &before, &format!("{what}: back"));
    }
}

/// "Scroll to end" leads to where all can be read.
#[test]
fn the_way_to_the_end_leads_over_the_notice() {
    let mut runtime = with_the_notice_in("scroll", NARROW);
    runtime.wheel(NARROW.0 / 2.0, NARROW.1 / 3.0, 600.0);
    settle(&mut runtime);
    assert!(main_of(&runtime).navigate.away);
    // The pill has the way itself, or it stands over the pill.
    let way = { ["pill-to-end", "to-end"].into_iter() }.find_map(|key| place_of(&runtime, key));
    press(&mut runtime, middle(way.expect("the way to the end")));
    for _ in 0..3 {
        settle(&mut runtime);
    }
    assert!(!main_of(&runtime).navigate.away);
    let (end, pill) = end_and_pill(&runtime);
    assert!(end <= pill + 0.5, "{end} under {pill}");
    let before = places(&runtime);
    line(&mut runtime, true);
    stays(&mut runtime, &before, "back");
}

/// The items of the thread are others.
fn other_items(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Vec<Arc<Item>>)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items: Vec<Arc<Item>> = thread.items.to_vec();
        change(&mut items);
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
}

/// An answer is written under the last one.
fn comes(runtime: &mut Runtime<App>, id: &str, text: &str) {
    other_items(runtime, |items| {
        let last = { items.iter().rev() }.find(|one| matches!(one.kind, Kind::Assistant { .. }));
        let mut next = Item::clone(last.expect("an answer"));
        next.id = id.to_owned();
        next.kind = Kind::Assistant {
            text: text.to_owned(),
            streaming: false,
        };
        items.push(Arc::new(next));
    });
}

fn to_the_turn_before(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        assert!(main.step_turn(false));
        navigate_view::show(main, tx);
    });
    for _ in 0..3 {
        time_goes_on(runtime);
        settle(runtime);
    }
}

/// Who jumps to an earlier turn out of the room that the notice has left reads on there, whatever
/// is written at the end, and has the way back to it. The same for a jump while the line is cut.
#[test]
fn a_jump_out_of_the_room_of_the_notice_is_not_taken_back() {
    for (size, room, cut) in [
        (NARROW, true, false),
        (NARROW, true, true),
        (NARROW, false, true),
        (SIZE, true, false),
        (SIZE, false, true),
    ] {
        let what = format!("{size:?}, in the room: {room}, cut: {cut}");
        let mut runtime = with_the_notice_in("scroll", size);
        if room {
            to_the_very_end(&mut runtime, size);
        }
        if !cut {
            line(&mut runtime, true);
            time_goes_on(&mut runtime);
            settle(&mut runtime);
        }
        to_the_turn_before(&mut runtime);
        assert!(main_of(&runtime).navigate.away, "{what}");
        let before = places(&runtime);
        if cut {
            line(&mut runtime, true);
            stays(&mut runtime, &before, &format!("{what}: back"));
        }
        comes(&mut runtime, "one", &"The lamp is lit.\n\n".repeat(20));
        stays(&mut runtime, &before, &format!("{what}: an answer"));
        assert!(main_of(&runtime).navigate.away, "{what}");
        assert!(place_of(&runtime, "to-end").is_some(), "{what}");
    }
}

/// Earlier messages come above what is read, and do not fill the room under it.
#[test]
fn earlier_messages_leave_the_room_of_the_notice() {
    let mut runtime = with_the_notice_in("scroll", NARROW);
    to_the_very_end(&mut runtime, NARROW);
    line(&mut runtime, true);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    let before = places(&runtime);
    other_items(&mut runtime, |items| {
        let earlier = { items.iter().take(20).enumerate() }.map(|(at, one)| {
            let mut one = Item::clone(one);
            one.id = format!("earlier-{at}");
            one.message = one.message.map(|_| format!("earlier-{at}"));
            Arc::new(one)
        });
        let earlier: Vec<_> = earlier.collect();
        items.splice(0..0, earlier);
    });
    stays(&mut runtime, &before, "earlier messages");
}

/// With the connection there too, a notice that wraps in a narrow window has room for its whole line.
#[test]
fn another_notice_that_wraps_covers_no_words_either() {
    let size = (NARROW.0, 520.0);
    let mut runtime = scene_in("pill-changed", size, goes_on);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let thread = main.thread_id().expect("a thread").to_owned();
        let shell = Arc::make_mut(&mut main.view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == thread);
        let row = Arc::make_mut(row.expect("its row"));
        row.branch = Some("fix/fog-horn".into());
        row.worktree = false;
        main.draft.replace_text("And the door?");
    });
    for _ in 0..3 {
        time_goes_on(&mut runtime);
        settle(&mut runtime);
    }
    let face = main_of(&runtime).pill_face(goes_on());
    assert!(face.is_some_and(|face| face.about == About::Notice(Over::Branch)));
    let room = place_of(&runtime, "timeline-end").expect("the room")[3];
    assert!(room > 40.0, "it does not wrap: {room}");
    to_the_very_end(&mut runtime, size);
    let (end, pill) = end_and_pill(&runtime);
    assert!(end <= pill + 0.5, "{end} under {pill}");
}

/// What is written after the line is back fills the room that the notice has left, before it pushes
/// up what is read.
#[test]
fn an_answer_fills_the_room_of_the_notice() {
    let mut runtime = with_the_notice_in("scroll", NARROW);
    to_the_very_end(&mut runtime, NARROW);
    line(&mut runtime, true);
    for _ in 0..3 {
        time_goes_on(&mut runtime);
        settle(&mut runtime);
    }
    let room = |runtime: &Runtime<App>| place_of(runtime, "timeline-end").expect("the room")[3];
    let (before, had) = (places(&runtime), room(&runtime));
    assert!(had > 60.0, "{had}");
    comes(&mut runtime, "one", "Shut.");
    for at in 0..40 {
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
        let now = places(&runtime);
        // The time stands under the last answer only.
        let gone = { before.iter() }.filter(|(path, (_, was))| {
            let stays = now
                .get(*path)
                .is_some_and(|(_, is)| (is[1] - was[1]).abs() < 0.5);
            !stays && !path.contains("/meta/")
        });
        let gone: Vec<_> = gone.collect();
        assert!(gone.is_empty(), "frame {at}: {gone:#?}");
    }
    assert!(room(&runtime) < had - 10.0, "{had} to {}", room(&runtime));
    assert!(!main_of(&runtime).navigate.away);
    // More than fits into it: the end is followed again.
    comes(&mut runtime, "two", &"The lamp is lit.\n\n".repeat(20));
    settle(&mut runtime);
    settle(&mut runtime);
    assert!(room(&runtime) < 40.0);
    assert!(!main_of(&runtime).navigate.away);
}

/// The answers of a workflow's question are greyed while the line is cut. A number still picks one,
/// and Return says why it does not go; the choice and its reason stay, and go once.
#[test]
fn the_answer_to_a_workflow_waits_for_the_line() {
    let sent = |runtime: &Runtime<App>| calls_of(runtime, "workflows.answer");
    for scene in ["workflows-question", "workflows-run-asks"] {
        let mut runtime = scene_in(scene, SIZE, goes_on);
        stands(&mut runtime);
        let choices = ["workflow-choice-Ship", "workflow-choice-Hold"];
        let where_they_are =
            |runtime: &Runtime<App>| choices.map(|key| place_of(runtime, key).expect("a choice"));
        let before = where_they_are(&runtime);
        line(&mut runtime, false);
        settle(&mut runtime);
        assert_eq!(where_they_are(&runtime), before, "{scene}");
        for key in choices {
            assert!(is_off(&runtime, key), "{scene}: {key}");
            let all = runtime.elements();
            let button = keyed(&all, key)[0];
            assert_eq!(button.help.as_deref(), Some(WHY), "{scene}: {key}");
            assert!(button.focusable, "{scene}: {key}");
            runtime.click(key);
            settle(&mut runtime);
        }
        assert_eq!(sent(&runtime), 0, "{scene}");
        if scene == "workflows-question" {
            for (key, toast) in [
                (rune::Key::Text("1".to_owned()), None),
                (rune::Key::Enter, Some(WHY)),
            ] {
                runtime.key(rune::KeyEvent::from(key));
                settle(&mut runtime);
                let said = toasted(&runtime).map(|(title, _)| title);
                assert_eq!(said.as_deref(), toast);
            }
            assert_eq!(sent(&runtime), 0);
            line(&mut runtime, true);
            settle(&mut runtime);
            // It is still picked.
            for _ in 0..2 {
                runtime.key(rune::KeyEvent::from(rune::Key::Enter));
                settle(&mut runtime);
            }
        } else {
            line(&mut runtime, true);
            settle(&mut runtime);
            assert!(!is_off(&runtime, choices[0]));
            for _ in 0..2 {
                runtime.click(choices[0]);
                settle(&mut runtime);
            }
        }
        assert_eq!(sent(&runtime), 1, "{scene}");
    }
}

/// A message field that grows by a line under the notice pulls nothing to the end.
#[test]
fn a_line_in_the_field_does_not_jump_to_the_end() {
    let mut runtime = with_the_notice();
    let before = places(&runtime);
    let high = |runtime: &Runtime<App>| place_of(runtime, "message").expect("the field")[3];
    let was = high(&runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.draft.replace_text("One line\nand another");
    });
    stays(&mut runtime, &before, "a line more");
    assert!(high(&runtime) > was + 10.0, "the field has grown");
}

/// What answers the card of a secret, and that of a link.
const SECRET: &str = "secrets.answerRequest";
const LINK: &str = "peerLinks.answerRequest";

fn calls_of(runtime: &Runtime<App>, method: &str) -> usize {
    crate::mcp_sign_in::sent(runtime, method).len()
}

fn types_secret(runtime: &mut Runtime<App>) {
    let all = runtime.elements();
    let field = { all.iter() }
        .find(|one| one.path.contains("/secret/fields/field-0/") && one.path.ends_with("/input"));
    let field = field.expect("the field of the secret").path.to_string();
    runtime.click(&field);
    type_in(runtime, "hush-4471");
    settle(runtime);
}

/// The parts of a card with a field, without the keys that are typed.
fn card_parts(runtime: &Runtime<App>, card: &str) -> Places {
    let all = runtime.elements();
    let parts = { all.iter() }.filter(|one| one.path.contains(card) && !one.exiting);
    let named = parts.filter_map(|one| {
        let words = one.label.as_ref().or(one.text.as_ref())?;
        let at = [one.rect[0], one.rect[1]];
        Some((one.path.to_string(), (words.clone(), at)))
    });
    named.collect()
}

/// A secret waits in its field for the line. The buttons are greyed, say why and stay where they
/// are, and neither a press nor Return sends it; with the line back it goes once.
#[test]
fn a_secret_waits_for_the_line_in_its_field() {
    for size in [SIZE, NARROW] {
        let mut runtime = scene_in("secret", size, goes_on);
        stands(&mut runtime);
        types_secret(&mut runtime);
        let before = card_parts(&runtime, "/secret/");
        assert!(before.len() > 3);
        line(&mut runtime, false);
        settle(&mut runtime);
        let same = moved(&before, &card_parts(&runtime, "/secret/")).is_empty();
        assert!(same, "{size:?}: the card moved");
        let all = runtime.elements();
        for key in ["save", "decline"] {
            assert!(is_off(&runtime, key), "{key}");
            let button = keyed(&all, key)[0];
            assert_eq!(button.help.as_deref(), Some(WHY), "{key}");
            assert!(button.focusable, "{key}");
            runtime.click(key);
            settle(&mut runtime);
        }
        assert_eq!(calls_of(&runtime, SECRET), 0);
        // The keyboard is still in the field.
        runtime.key(rune::KeyEvent::from(rune::Key::Enter));
        settle(&mut runtime);
        assert_eq!(calls_of(&runtime, SECRET), 0);
        let said = toasted(&runtime).map(|(title, _)| title);
        assert_eq!(said.as_deref(), Some(WHY));
        let kept = |runtime: &Runtime<App>| {
            let form = main_of(runtime).secrets.form("waits").expect("the card");
            form.fields[0].text == "hush-4471"
        };
        assert!(kept(&runtime), "what was typed is gone");
        line(&mut runtime, true);
        stands(&mut runtime);
        assert!(kept(&runtime), "what was typed is gone");
        assert!(!is_off(&runtime, "save") && !is_off(&runtime, "decline"));
        runtime.click("save");
        settle(&mut runtime);
        runtime.click("save");
        settle(&mut runtime);
        assert_eq!(calls_of(&runtime, SECRET), 1);
    }
}

/// Without anything typed "Save securely" is off for that reason again once the line is back.
#[test]
fn an_empty_secret_is_not_sent_after_the_line_either() {
    let mut runtime = scene_in("secret", SIZE, goes_on);
    stands(&mut runtime);
    for is in [false, true] {
        line(&mut runtime, is);
        settle(&mut runtime);
        assert!(is_off(&runtime, "save"), "{is}");
        assert_eq!(is_off(&runtime, "decline"), !is);
    }
    runtime.click("save");
    settle(&mut runtime);
    assert_eq!(calls_of(&runtime, SECRET), 0);
    runtime.click("decline");
    settle(&mut runtime);
    assert_eq!(calls_of(&runtime, SECRET), 1);
}

/// The card of a link likewise. Its dialog, open as the line goes, keeps the code.
#[test]
fn a_link_waits_for_the_line() {
    let mut runtime = scene_in("link", SIZE, goes_on);
    stands(&mut runtime);
    let before = card_parts(&runtime, "/link/");
    line(&mut runtime, false);
    settle(&mut runtime);
    let moved = moved(&before, &card_parts(&runtime, "/link/"));
    assert!(moved.is_empty(), "{moved:#?}");
    for key in ["review", "decline"] {
        assert!(is_off(&runtime, key), "{key}");
        let all = runtime.elements();
        assert_eq!(keyed(&all, key)[0].help.as_deref(), Some(WHY), "{key}");
        runtime.click(key);
        settle(&mut runtime);
    }
    assert!(main_of(&runtime).link_cards.dialog().is_none());
    assert_eq!(calls_of(&runtime, LINK), 0);
    line(&mut runtime, true);
    stands(&mut runtime);
    runtime.click("decline");
    settle(&mut runtime);
    assert_eq!(calls_of(&runtime, LINK), 1);

    let mut runtime = scene_in("link-dialog", SIZE, goes_on);
    stands(&mut runtime);
    let all = runtime.elements();
    let field = { all.iter() }
        .find(|one| one.path.contains("/code") && one.path.ends_with("/input"))
        .expect("the field for the code");
    runtime.click(&field.path);
    type_in(&mut runtime, "PAIR-hush");
    settle(&mut runtime);
    line(&mut runtime, false);
    settle(&mut runtime);
    assert!(is_off(&runtime, "answer-link"));
    runtime.click("answer-link");
    settle(&mut runtime);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert_eq!(calls_of(&runtime, LINK), 0);
    line(&mut runtime, true);
    stands(&mut runtime);
    let dialog = main_of(&runtime).link_cards.dialog();
    let kept = dialog.is_some_and(|open| open.code.text == "PAIR-hush");
    assert!(kept, "the code is gone");
    runtime.click("answer-link");
    settle(&mut runtime);
    assert_eq!(calls_of(&runtime, LINK), 1);
}

/// The card of a move to another machine likewise. The machine that is chosen stays chosen.
#[test]
fn a_move_to_another_machine_waits_for_the_line() {
    let moves = ["threadHandoff.start", "threadHandoff.cancel"];
    for scene in ["handoff-card-named", "handoff-card-links"] {
        let mut runtime = scene_in(scene, SIZE, goes_on);
        stands(&mut runtime);
        assert!(!is_off(&runtime, "move") && !is_off(&runtime, "not-now"));
        let before = card_parts(&runtime, "/handoff/");
        assert!(before.len() > 3, "{scene}");
        line(&mut runtime, false);
        settle(&mut runtime);
        let moved = moved(&before, &card_parts(&runtime, "/handoff/"));
        assert!(moved.is_empty(), "{scene}: {moved:#?}");
        for key in ["move", "not-now"] {
            assert!(is_off(&runtime, key), "{scene}: {key}");
            let all = runtime.elements();
            let button = keyed(&all, key)[0];
            assert_eq!(button.help.as_deref(), Some(WHY), "{scene}: {key}");
            assert!(button.focusable, "{scene}: {key}");
            runtime.click(key);
            settle(&mut runtime);
        }
        for call in moves {
            assert_eq!(calls_of(&runtime, call), 0, "{scene}: {call}");
        }
        line(&mut runtime, true);
        stands(&mut runtime);
        assert!(!is_off(&runtime, "move"), "{scene}");
        runtime.click("not-now");
        settle(&mut runtime);
        assert_eq!(calls_of(&runtime, moves[1]), 1, "{scene}");
    }
}

/// A thread beside a workflow's run says it in the bar over it, which is there already.
#[test]
fn a_thread_beside_a_run_says_that_the_line_is_cut() {
    for size in [NARROW, (1_900.0, 900.0)] {
        let mut runtime = scene_in("side-find-twice", size, goes_on);
        settle(&mut runtime);
        let beside = |runtime: &Runtime<App>| {
            let all = runtime.elements();
            let bar = { all.iter() }
                .filter(|one| !one.exiting && one.path.contains("/workflow-linked-bar/"));
            let told = bar.filter(|one| one.key.as_deref() == Some("side-away"));
            told.map(|one| one.rect[2]).collect::<Vec<_>>()
        };
        let under = |runtime: &Runtime<App>| place_of(runtime, "workflow-linked-item");
        assert!(beside(&runtime).is_empty());
        let before = under(&runtime);
        assert!(before.is_some());
        line(&mut runtime, false);
        time_goes_on(&mut runtime);
        later(2.5);
        time_goes_on(&mut runtime);
        settle(&mut runtime);
        let told = beside(&runtime);
        assert!(told.len() == 1 && told[0] > 20.0, "{size:?}: {told:?}");
        assert_eq!(under(&runtime), before, "{size:?}");
        line(&mut runtime, true);
        settle(&mut runtime);
        assert!(beside(&runtime).is_empty());
    }
}
