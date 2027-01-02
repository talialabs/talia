//! The pictures of a server that is not on this computer: what is asked for, and in which order
//! (`viewer/ahead.rs`). The server answers only when a test says so.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::SIZE;
use talia_native::app::{App, Main, Server};
use talia_native::viewer_scenes::serve;
use talia_native_client::client::InUse;
use talia_native_client::connection::State;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind};
use talia_native_client::{Action, Beside, Event, NOT_REACHED, Refusal};

use crate::conversation::{pictures_asked, sent_in, twelve_pictures};
use crate::forks::side_faults::{hear, open_aside};
use crate::late_others::{breaks, comes_back, files, refused as all_refused};
use crate::side_navigate::push;
use crate::window::{actions, main_of};
use crate::{goes_on, later, scene_in, settle};

/// Another computer in the home network, and a server on this one.
pub(crate) const FAR: &str = "http://192.168.1.20:3773";
pub(crate) const NEAR: &str = "http://127.0.0.1:3773";

/// So many messages with a picture each, `shot-0` the oldest.
const PICTURES: usize = 24;

/// A message is 299 points tall, its picture 192 of them, and the last one ends 113 points above the
/// window's end. So in this window the three last pictures show, and the next one up ends 137 points
/// above the conversation: within the margin. The one above that ends 436 above it. In a window
/// of [`SIZE`] the next one up is 277 points off.
const TALL: (f32, f32) = (SIZE.0, 1000.0);

/// In a window this high four pictures show, one more than are on their way at a time.
const FOUR: (f32, f32) = (SIZE.0, 1300.0);

fn place(id: &str) -> usize {
    id["shot-".len()..].parse().expect("its place")
}

/// A thread of [`PICTURES`] pictures from a server at `origin`, opened at its end.
pub(crate) fn opened(origin: &str) -> Runtime<App> {
    opened_in(origin, TALL)
}

fn opened_in(origin: &str, size: (f32, f32)) -> Runtime<App> {
    opened_with(origin, size, |sent| {
        let both = [twelve_pictures(sent, "old"), twelve_pictures(sent, "new")];
        let items = both.concat().into_iter().enumerate().map(|(at, mut item)| {
            let one = Arc::make_mut(&mut item);
            one.id = format!("sent-{at}");
            one.message = Some(one.id.clone());
            if let Kind::User { attachments, .. } = &mut one.kind {
                attachments[0]["id"] = format!("shot-{at}").into();
            }
            item
        });
        items.collect()
    })
}

/// A thread of what `items` makes of a sent message with a picture.
fn opened_with(
    origin: &str,
    size: (f32, f32),
    items: impl FnOnce(&Item) -> Vec<Arc<Item>>,
) -> Runtime<App> {
    let mut runtime = scene_in("sent-pictures", size, goes_on);
    let sent: Item = sent_in(main_of(&runtime).view.thread.as_ref().expect("a thread"));
    runtime.update(|app, _| {
        arrives(
            app.main_mut().expect("the main screen"),
            origin,
            items(&sent),
        );
    });
    settle(&mut runtime);
    runtime
}

/// The thread is opened, and the server at `origin` sends it.
fn arrives(main: &mut Main, origin: &str, items: Vec<Arc<Item>>) {
    main.view.way = Some(InUse {
        saved: origin.to_owned(),
        origin: origin.to_owned(),
        refused: Vec::new(),
        pairs: false,
        quick: false,
    });
    main.open_thread("t3");
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    thread.id = "t3".to_owned();
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

/// Which of twelve pictures are asked for as the thread comes, before anything of it is drawn, in
/// their order. `turn` is done to the app and the messages before.
fn asked_undrawn(
    origin: &str,
    size: (f32, f32),
    turn: impl FnOnce(&mut Main, &mut Vec<Arc<Item>>),
) -> Vec<usize> {
    let mut runtime = scene_in("sent-pictures", size, goes_on);
    let sent = sent_in(main_of(&runtime).view.thread.as_ref().expect("a thread"));
    let mut asked = Vec::new();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut items = twelve_pictures(&sent, "shot");
        turn(main, &mut items);
        arrives(main, origin, items);
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let id = |action: &Action| match action {
            Action::Call { call, .. } if call.method == "assets.createUrl" => {
                let id = call.payload["resource"]["attachmentId"].as_str()?;
                id.starts_with("shot-").then(|| place(id))
            }
            _ => None,
        };
        asked = actions.iter().filter_map(id).collect();
    });
    asked
}

/// The places of the pictures that were asked for so far, in their order.
fn asked(runtime: &Runtime<App>) -> Vec<usize> {
    let asked = pictures_asked(runtime).into_iter();
    let ours = asked.filter(|id| id.starts_with("shot-"));
    let places = ours.map(|id| place(&id));
    places.filter(|at| *at < PICTURES).collect()
}

/// The server answers all that was asked, and the app looks again.
fn served(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        serve(app.main_mut().expect("the main screen"));
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Until the app asks for no more: neither for an address nor for what is at one.
fn all_served(runtime: &mut Runtime<App>) {
    let asks = |runtime: &Runtime<App>| {
        let of_a_picture = |action: &&Action| match action {
            Action::Call { call, .. } => call.method == "assets.createUrl",
            Action::Fetch { .. } => true,
            _ => false,
        };
        actions(runtime).iter().filter(of_a_picture).count()
    };
    let mut before = usize::MAX;
    while before != asks(runtime) {
        before = asks(runtime);
        served(runtime);
    }
}

fn wheel(runtime: &mut Runtime<App>, by: f32) {
    runtime.wheel(800.0, 450.0, by);
    settle(runtime);
}

/// Those that were asked for, the lowest first.
fn sorted(runtime: &Runtime<App>) -> Vec<usize> {
    let mut seen = asked(runtime);
    seen.sort_unstable();
    seen
}

/// Opened and left alone. Returns those that were asked for, the lowest first.
fn left_alone(origin: &str) -> (Runtime<App>, Vec<usize>) {
    left_alone_in(opened(origin))
}

fn left_alone_in(mut runtime: Runtime<App>) -> (Runtime<App>, Vec<usize>) {
    all_served(&mut runtime);
    later(10.0);
    served(&mut runtime);
    let seen = sorted(&runtime);
    (runtime, seen)
}

#[test]
fn from_another_computer_only_what_is_just_beyond_the_screen_is_got_ahead() {
    // While those on the screen are on their way, nothing else is.
    assert_eq!(sorted(&opened(FAR)), [21, 22, 23]);
    // Then the one within the margin, and no more.
    let (_, far) = left_alone(FAR);
    assert_eq!(far, [20, 21, 22, 23]);
    // A server on this computer: eight above what is on the screen follow.
    let (_, near) = left_alone(NEAR);
    assert!(near.len() >= far.len() + 6, "{near:?}");
    assert_eq!(near, (near[0]..PICTURES).collect::<Vec<_>>());
}

#[test]
fn what_lies_further_off_than_the_margin_waits() {
    let (_, far) = left_alone_in(opened_in(FAR, SIZE));
    assert_eq!(far, [21, 22, 23]);
}

#[test]
fn a_first_small_scroll_from_rest_shows_no_empty_box() {
    let (mut runtime, _) = left_alone(FAR);
    // Further than to the next picture and less than the margin; the server says nothing more.
    wheel(&mut runtime, 200.0);
    // The boxes that wait, by the height of their middle: under -60 none of them shows.
    let shown: Vec<f32> = { waiting(&runtime).into_iter() }
        .map(|(_, [_, y, _, high])| y + high / 2.0)
        .filter(|middle| *middle > -60.0)
        .collect();
    assert!(shown.is_empty(), "{shown:?}");
}

#[test]
fn a_slow_scroll_gets_the_next_ones_above_and_stops_with_it() {
    let (mut runtime, seen) = left_alone(FAR);
    let top = seen[0];
    // Somewhat past the next picture.
    for _ in 0..3 {
        wheel(&mut runtime, 120.0);
        served(&mut runtime);
    }
    later(1.0);
    all_served(&mut runtime);
    let mut new = asked(&runtime).split_off(seen.len());
    new.sort_unstable();
    // Those that came near the screen, and at most one beyond them.
    assert!((1..=3).contains(&new.len()), "{new:?}");
    assert_eq!(new, (top - new.len()..top).collect::<Vec<_>>());
    later(10.0);
    all_served(&mut runtime);
    assert_eq!(asked(&runtime).len(), seen.len() + new.len());
}

#[test]
fn a_flick_asks_for_few_on_the_way_and_for_those_where_it_ends() {
    let (mut runtime, seen) = left_alone(FAR);
    // Nothing comes while it flies.
    for _ in 0..40 {
        wheel(&mut runtime, 600.0);
    }
    let flying = asked(&runtime).split_off(seen.len());
    // Three at a time.
    assert!(flying.len() <= 3, "{flying:?}");
    assert!(!flying.contains(&0), "{flying:?}");
    later(1.0);
    all_served(&mut runtime);
    let mut there = asked(&runtime).split_off(seen.len() + flying.len());
    there.sort_unstable();
    // The first messages, which are on the screen now; those passed over are not asked for.
    assert_eq!(there.first(), Some(&0), "{there:?}");
    assert!(there.len() < 8, "{there:?}");
    assert_eq!(there, (0..there.len()).collect::<Vec<_>>());
    let all = asked(&runtime);
    assert!(all.len() < PICTURES, "{all:?}");

    // And back: what is here is not asked for again, and again only few on the way.
    for _ in 0..40 {
        wheel(&mut runtime, -600.0);
    }
    later(1.0);
    all_served(&mut runtime);
    let mut every = asked(&runtime);
    let count = every.len();
    every.sort_unstable();
    every.dedup();
    assert_eq!(every.len(), count, "each once");
    assert!(count < PICTURES, "{every:?}");
}

/// The numbers of the requests for the addresses of the `shot-` pictures, in their order.
fn requests(runtime: &Runtime<App>) -> Vec<u64> {
    let of_shot = |action: &Action| match action {
        Action::Call { number, call } if call.method == "assets.createUrl" => {
            let id = call.payload["resource"]["attachmentId"].as_str()?;
            id.starts_with("shot-").then_some(*number)
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(of_shot).collect()
}

/// What the server says of an attachment it does not have.
const NOT_THERE: &str = "AssetAttachmentNotFoundError";

/// The server says `no` to each of `numbers`, and the app looks again.
fn refused(runtime: &mut Runtime<App>, numbers: &[u64], tag: &str) {
    let numbers = numbers.to_vec();
    let tag = tag.to_owned();
    runtime.update(move |app, tx| {
        let main = app.main_mut().expect("the main screen");
        for number in numbers {
            let refusal = Refusal {
                tag: tag.clone(),
                text: "It was not to be had.".to_owned(),
            };
            let answer = Err(refusal);
            main.heard(Event::Answered { number, answer });
        }
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

pub(crate) fn connection(runtime: &mut Runtime<App>, state: State) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = state;
        main.show_at_once(view);
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The boxes of pictures that are not here, by their keys: one that is here is a button.
fn waiting(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| one.role != "button")
        .filter_map(|one| Some((one.key?, one.rect)))
        .filter(|(key, _)| key.starts_with("picture:shot-"))
        .collect()
}

/// Those of them that show, by their keys. The conversation begins 44 points
/// down.
fn empty_on_screen(runtime: &Runtime<App>, height: f32) -> Vec<String> {
    { waiting(runtime).into_iter() }
        .filter(|(_, [_, y, _, high])| y + high > 44.0 && *y < height - 113.0)
        .map(|(key, _)| key)
        .collect()
}

const FOUR_OF_THEM: [&str; 4] = ["four-0", "four-1", "four-2", "four-3"];

fn four_pictures() -> Vec<Value> {
    let picture = |id: &str| {
        json!({"type": "image", "id": id, "name": "shot.png", "mimeType": "image/png",
            "sizeBytes": 20_000})
    };
    FOUR_OF_THEM.map(picture).into()
}

/// A message with four pictures, and so much after it that it is above the screen.
fn four_far_above() -> Runtime<App> {
    opened_with(FAR, TALL, move |sent| {
        let message = |id: String, pictures: Vec<Value>| {
            let mut one = sent.clone();
            one.id = id.clone();
            one.message = Some(id);
            if let Kind::User { attachments, .. } = &mut one.kind {
                *attachments = pictures;
            }
            Arc::new(one)
        };
        let later = (0..16).map(|at| message(format!("later-{at}"), Vec::new()));
        let first = message("four".to_owned(), four_pictures());
        std::iter::once(first).chain(later).collect()
    })
}

/// Which of the four were asked for.
fn of_four(runtime: &Runtime<App>) -> Vec<String> {
    let mut asked = pictures_asked(runtime);
    asked.retain(|id| id.starts_with("four-"));
    asked.sort_unstable();
    asked
}

/// A fork shows what its thread has, and it stands in the panel with all four in sight.
fn fork_shows_four(runtime: &mut Runtime<App>) {
    open_aside(runtime);
    let shown = json!({"id": "four", "type": "user_message", "runId": "run", "nodeId": "node",
        "ordinal": 1, "status": "completed", "messageId": "four", "text": "Look.",
        "attachments": four_pictures()});
    hear(runtime, &[shown], &json!([]));
}

#[test]
fn a_picture_that_a_side_chat_shows_does_not_wait_for_room() {
    let mut runtime = four_far_above();
    assert!(of_four(&runtime).is_empty(), "it is far above the screen");
    fork_shows_four(&mut runtime);
    // Three is as many as may be on their way for the conversation; the server says nothing.
    assert_eq!(of_four(&runtime), FOUR_OF_THEM);
}

/// The conversation has them too, where their message is far above the screen, also when it was
/// scrolled there and back while the side chat stood beside it.
#[test]
fn a_picture_that_a_side_chat_shows_is_asked_for_by_the_next_connection() {
    for scrolled in [false, true] {
        let mut runtime = four_far_above();
        fork_shows_four(&mut runtime);
        if scrolled {
            for by in [20_000.0, -20_000.0] {
                wheel(&mut runtime, by);
                later(10.0);
                settle(&mut runtime);
            }
        }
        all_refused(&mut runtime, "", "The disk does not answer.");
        let before = of_four(&runtime).len();
        breaks(&mut runtime);
        assert_eq!(of_four(&runtime).len(), before);
        comes_back(&mut runtime);
        assert_eq!(of_four(&runtime).len(), before + 4, "{scrolled}");
    }
}

/// A side chat in the panel, in a tab and in the panel again: each time another pane has it, with
/// its own pictures, and those that failed there come with the next connection.
#[test]
fn what_failed_in_a_side_chat_is_asked_for_where_it_went() {
    let mut runtime = four_far_above();
    open_aside(&mut runtime);
    let sent = json!({"id": "four", "type": "user_message", "runId": "run", "nodeId": "node",
        "ordinal": 1, "status": "completed", "messageId": "four", "text": "Look.",
        "attachments": four_pictures()});
    let answer = json!({"id": "named", "type": "assistant_message", "runId": "run",
        "nodeId": "node", "ordinal": 2, "status": "completed", "messageId": "named",
        "text": "![The chart](/srv/pics/aside.png)", "streaming": false});
    hear(&mut runtime, &[sent, answer], &json!([]));
    for way in [None, Some("to-tab"), Some("to-panel")] {
        if let Some(way) = way {
            push(&mut runtime, way);
            settle(&mut runtime);
        }
        let asked = |runtime: &Runtime<App>| (of_four(runtime).len(), files(runtime, "aside.png"));
        let (sent, named) = asked(&runtime);
        assert!(sent >= 4 && named >= 1, "{way:?}: {sent} {named}");
        all_refused(&mut runtime, "", "The disk does not answer.");
        assert_eq!(asked(&runtime), (sent, named), "{way:?}: not by itself");
        breaks(&mut runtime);
        assert_eq!(asked(&runtime), (sent, named), "{way:?}: no connection");
        comes_back(&mut runtime);
        assert_eq!(asked(&runtime), (sent + 4, named + 1), "{way:?}");
    }
}

#[test]
fn what_waits_for_room_is_got_where_a_scroll_ends() {
    // Messages with a picture and answers that name one, in turn.
    let mut runtime = opened_with(FAR, TALL, |sent| {
        let both = [twelve_pictures(sent, "old"), twelve_pictures(sent, "new")];
        let items = both.concat().into_iter().enumerate().map(|(at, mut item)| {
            let one = Arc::make_mut(&mut item);
            one.id = format!("sent-{at}");
            one.message = Some(one.id.clone());
            // Of no run, so that no turn folds its answers away.
            one.run = None;
            if at % 2 == 1 {
                let text = format!("Chart {at}.\n\n![The chart](/srv/pics/{at}.png)");
                one.kind = Kind::Assistant {
                    text,
                    streaming: false,
                };
            } else if let Kind::User { attachments, .. } = &mut one.kind {
                attachments[0]["id"] = format!("shot-{at}").into();
            }
            item
        });
        items.collect()
    });
    all_served(&mut runtime);
    let named = |runtime: &Runtime<App>, at: usize| {
        let path = format!("/pics/{at}.png");
        actions(runtime).iter().any(|action| match action {
            Action::Call { call, .. } if call.method == "assets.createUrl" => {
                let asked = call.payload["resource"]["path"].as_str();
                asked.is_some_and(|asked| asked.ends_with(&path))
            }
            _ => false,
        })
    };
    // Up by flicks with nothing answered, so that the line is full, and a rest after each.
    for stop in 0..3 {
        for _ in 0..8 {
            wheel(&mut runtime, 400.0);
        }
        later(1.0);
        all_served(&mut runtime);
        let empty = empty_on_screen(&runtime, TALL.1);
        assert!(empty.is_empty(), "stop {stop}: {empty:?}");
        let middles = (1..PICTURES).step_by(2).filter_map(|at| {
            let (_, middle) = runtime.find(&format!("sent-{at}"))?;
            (middle > 44.0 && middle < TALL.1 - 113.0).then_some(at)
        });
        for at in middles {
            assert!(named(&runtime, at), "stop {stop}: the answer {at}");
        }
    }
}

#[test]
fn while_one_in_sight_is_on_its_way_a_scroll_gets_nothing_ahead() {
    let (mut runtime, seen) = left_alone(FAR);
    let top = seen[0];
    let new = |runtime: &Runtime<App>| asked(runtime).split_off(seen.len());
    // The next one up comes into sight, fast enough for two. The list tells of the move before
    // that picture says that it is in sight, so the one beyond it starts with it.
    wheel(&mut runtime, 500.0);
    assert_eq!(new(&runtime), [top - 1, top - 2]);
    // The one ahead is over, the one in sight is still on its way, and the scroll goes on.
    let ahead = *requests(&runtime).last().expect("a request");
    refused(&mut runtime, &[ahead], NOT_THERE);
    wheel(&mut runtime, 100.0);
    assert_eq!(new(&runtime), [top - 1, top - 2]);
}

#[test]
fn a_picture_that_cannot_be_had_gives_its_place_back() {
    let mut runtime = opened_in(FAR, FOUR);
    assert_eq!(asked(&runtime).len(), 3);
    let first = requests(&runtime)[0];
    refused(&mut runtime, &[first], NOT_THERE);
    assert_eq!(sorted(&runtime), [20, 21, 22, 23]);
}

/// How often the first sent picture was asked for when its file does not come, for `why`, each time.
fn asks_without_a_file(why: &str) -> (Runtime<App>, usize) {
    let mut runtime = opened_in(FAR, FOUR);
    let first = asked(&runtime)[0];
    let asks = |runtime: &Runtime<App>| {
        let all = asked(runtime).into_iter().zip(requests(runtime));
        let of_first = all.filter(|(at, _)| *at == first);
        of_first.map(|(_, number)| number).collect::<Vec<_>>()
    };
    let mut done = 0;
    while let Some(number) = asks(&runtime).get(done).copied() {
        done += 1;
        assert!(done < 5, "it is asked for without end");
        let fetches = |runtime: &Runtime<App>| {
            let fetch = |action: &Action| match action {
                Action::Fetch { number, .. } => Some(*number),
                _ => None,
            };
            actions(runtime).iter().rev().find_map(fetch)
        };
        let before = fetches(&runtime);
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let answer = Ok(json!({ "relativeUrl": "/api/assets/t/shot.png" }));
            main.heard(Event::Answered { number, answer });
        });
        settle(&mut runtime);
        let number = fetches(&runtime).expect("the file is got");
        assert_ne!(before, Some(number));
        let file = Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: why.to_owned(),
        });
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Fetched { number, file });
        });
        settle(&mut runtime);
    }
    (runtime, done)
}

#[test]
fn a_picture_that_the_server_answers_with_an_error_is_asked_for_once() {
    let why = "The server answered with 500 Internal Server Error.";
    let (mut runtime, asks) = asks_without_a_file(why);
    assert_eq!(asks, 1);
    let first = asked(&runtime)[0];
    let elements = runtime.elements();
    let says = |one: &rune::ElementInfo| one.label.as_ref().is_some_and(|all| all.contains(why));
    assert!(elements.iter().any(says), "the reason at once");
    let retry = elements.iter().find(|one| {
        let label = one.label.as_deref().unwrap_or_default();
        one.role == "button" && label.starts_with("Retry loading the image")
    });
    let retry = retry.expect("Retry").path.clone();
    runtime.click(&retry);
    settle(&mut runtime);
    let of_first = asked(&runtime).into_iter().filter(|at| *at == first);
    assert_eq!(of_first.count(), 2, "a press asks");
}

/// The line may have died before the connection there is now: once more by itself, not for ever.
#[test]
fn a_picture_that_was_lost_on_the_way_is_asked_for_once_more() {
    let (_, asks) = asks_without_a_file("The server did not answer in time.");
    assert_eq!(asks, 2);
}

#[test]
fn what_waits_for_room_is_got_when_a_lost_connection_is_back() {
    let mut runtime = opened_in(FAR, FOUR);
    assert_eq!(asked(&runtime).len(), 3);
    let lost = State::Waiting {
        failures: 1,
        reason: "Connection refused".into(),
    };
    connection(&mut runtime, lost);
    let under_way = requests(&runtime);
    refused(&mut runtime, &under_way, NOT_REACHED);
    assert_eq!(asked(&runtime).len(), 3, "nothing while there is no server");
    connection(&mut runtime, State::Connected { failures: 0 });
    all_served(&mut runtime);
    let here = sorted(&runtime);
    let shown = [20, 21, 22, 23];
    assert!(shown.iter().all(|at| here.contains(at)), "{here:?}");
    let empty = empty_on_screen(&runtime, FOUR.1);
    assert!(empty.is_empty(), "{empty:?}");
}

#[test]
fn two_panes_with_the_same_pictures_both_get_them() {
    let mut runtime = opened_in(FAR, TALL);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut thread = main.view.thread.clone().expect("a thread");
        Arc::make_mut(&mut thread).id = "t1".to_owned();
        let one = Beside {
            thread,
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        let left = main.pane();
        main.open_beside("t1", Direction::Right);
        main.focus_pane(left);
        let mut view = main.view.clone();
        view.beside = Arc::new([("t1".to_owned(), one)].into());
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    let waiting = empty_on_screen(&runtime, TALL.1);
    let newest = waiting.iter().filter(|key| *key == "picture:shot-23");
    assert_eq!(newest.count(), 2, "{waiting:?}");
    all_served(&mut runtime);
    // Also those that waited for room, which the second pane finds by its own rows.
    let empty = empty_on_screen(&runtime, TALL.1);
    assert!(empty.is_empty(), "{empty:?}");
}

#[test]
fn what_an_opened_thread_ends_with_is_asked_for_before_it_is_drawn() {
    let nothing = |_: &mut Main, _: &mut Vec<Arc<Item>>| ();
    // Those that show, as in `from_another_computer_only_what_is_just_beyond_the_screen_is_got_ahead`.
    assert_eq!(asked_undrawn(FAR, TALL, nothing), [11, 10, 9]);
    assert_eq!(asked_undrawn(NEAR, TALL, nothing), [11, 10, 9]);
    // No more than may be on their way at a time, though four show.
    assert_eq!(asked_undrawn(FAR, FOUR, nothing), [11, 10, 9]);
    // In a low window fewer are sure to show.
    let low = asked_undrawn(FAR, (SIZE.0, 700.0), nothing);
    assert_eq!(low, [11, 10]);
}

#[test]
fn a_picture_above_a_long_end_is_asked_for_only_once_it_is_seen() {
    let long = |_: &mut Main, items: &mut Vec<Arc<Item>>| {
        let mut last = (**items.last().expect("a message")).clone();
        last.id = "long".to_owned();
        last.message = Some(last.id.clone());
        last.kind = Kind::Assistant {
            text: "One more line of a long answer.\n\n".repeat(60),
            streaming: false,
        };
        items.push(Arc::new(last));
    };
    assert!(asked_undrawn(FAR, TALL, long).is_empty());
}

#[test]
fn a_thread_that_opens_at_its_last_message_asks_for_what_is_seen_there() {
    let turned = |main: &mut Main, items: &mut Vec<Arc<Item>>| {
        main.keep_preference("openThreadsAtLastUserMessage", json!(true));
        let mut last = (**items.last().expect("a message")).clone();
        last.id = "answer".to_owned();
        last.message = Some(last.id.clone());
        last.kind = Kind::Assistant {
            text: "Seen.".to_owned(),
            streaming: false,
        };
        items.push(Arc::new(last));
    };
    assert!(asked_undrawn(FAR, TALL, turned).is_empty());
}

/// All of a thread's pictures failed, and the connection comes back: those on the screen are asked
/// for, no more at a time than when it was opened, and what is far away waits until it is seen.
#[test]
fn a_new_connection_asks_for_what_failed_as_for_a_thread_that_opens() {
    let mut runtime = opened_in(FAR, FOUR);
    for _ in 0..40 {
        all_refused(&mut runtime, "", "The disk does not answer.");
        wheel(&mut runtime, 500.0);
    }
    all_refused(&mut runtime, "", "The disk does not answer.");
    let mut every = asked(&runtime);
    every.sort_unstable();
    every.dedup();
    assert_eq!(every.len(), PICTURES, "{every:?}");
    wheel(&mut runtime, -20_000.0);
    later(10.0);
    let before = asked(&runtime).len();
    breaks(&mut runtime);
    comes_back(&mut runtime);
    let new = asked(&runtime)[before..].to_vec();
    assert_eq!(new, [20, 21, 22], "in sight, in their order");
    all_served(&mut runtime);
    let new = asked(&runtime)[before..].to_vec();
    assert!(new.contains(&23), "{new:?}");
    assert!(new.iter().all(|at| *at >= 18), "{new:?}");
    // And the others as they come into sight.
    for _ in 0..40 {
        wheel(&mut runtime, 500.0);
        all_served(&mut runtime);
    }
    let mut new = asked(&runtime)[before..].to_vec();
    new.sort_unstable();
    new.dedup();
    assert_eq!(new.len(), PICTURES, "{new:?}");
}
