//! Where the conversation stands while pages of older turns arrive: what is read stays where it
//! is, and reaching the top asks for one page, not for all of them.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::{Action, Beside, View};

use crate::drag_motion::card;
use crate::split::inside;
use crate::window::{actions, main_of};
use crate::{FRAME, scene, settle};

/// The conversation's middle in the window of the scenes.
const OVER: (f32, f32) = (600.0, 400.0);

/// Changes the thread as the client's next view does.
fn view(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ThreadView)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        change(&mut thread);
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    drawn(runtime);
}

/// Lets what a layout asks for happen.
fn drawn(runtime: &mut Runtime<App>) {
    for _ in 0..120 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

/// A page of older turns arrives: twenty messages before those that were there.
fn older_page(runtime: &mut Runtime<App>, page: &str) {
    view(runtime, |thread| {
        let mut items: Vec<Arc<Item>> = (0..20)
            .map(|n| {
                let mut new = (*thread.items[0]).clone();
                new.id = format!("{page}-{n}");
                new.message = Some(new.id.clone());
                Arc::new(new)
            })
            .collect();
        items.extend(thread.items.iter().cloned());
        thread.items = items.into();
    });
}

/// The view with twenty messages, each a row, before those that were there.
fn with_older(mut view: View) -> View {
    let mut thread = view.thread.as_deref().expect("a thread").clone();
    let new = (0..20).map(|n| {
        let mut new = (*thread.items[0]).clone();
        new.id = format!("older-{n}");
        new.message = Some(new.id.clone());
        Arc::new(new)
    });
    let items: Vec<_> = new.chain(thread.items.iter().cloned()).collect();
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    view
}

/// How far down the window an element starts.
fn top(runtime: &Runtime<App>, key: &str) -> f32 {
    let found = (runtime.elements().into_iter()).find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect[1]
}

/// How often the page before was asked for.
fn asked(runtime: &Runtime<App>) -> usize {
    let asked = actions(runtime).iter();
    asked
        .filter(|action| matches!(action, Action::LoadOlder))
        .count()
}

fn to_the_top(runtime: &mut Runtime<App>) {
    runtime.wheel(OVER.0, OVER.1, 100_000.0);
    drawn(runtime);
}

/// Where a message stands among the rows, and those that are in sight.
fn row_and_seen(runtime: &Runtime<App>, turn: usize) -> (usize, std::ops::Range<usize>) {
    let main = main_of(runtime);
    (main.navigate.turns[turn], main.navigate.seen.clone())
}

#[test]
fn at_the_top_the_rows_in_sight_are_known_at_once_too() {
    let mut runtime = scene("turns-older");
    to_the_top(&mut runtime);
    let (first, seen) = row_and_seen(&runtime, 0);
    assert!(first > 0 && seen.contains(&first), "{first} in {seen:?}");
    let mut at_once = 0..0;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_at_once(with_older(main.view.clone()));
        at_once = main.navigate.seen.clone();
    });
    let (now, _) = row_and_seen(&runtime, 20);
    assert_eq!(now, first + 20, "the same message");
    assert!(at_once.contains(&now), "{now} in {at_once:?}");
}

/// With the reader at the top, a page arrives: the first message that was in sight stays where
/// it is, and nothing more is asked for until the reader goes up again.
fn stays_when_a_page_comes(runtime: &mut Runtime<App>) {
    assert!(
        asked(runtime) > 0,
        "reaching the top asks for the page before"
    );
    let before = top(runtime, "ask-0");
    let so_far = asked(runtime);
    older_page(runtime, "older");
    let after = top(runtime, "ask-0");
    assert!((after - before).abs() < 1.0, "{before} became {after}");
    assert_eq!(
        asked(runtime),
        so_far,
        "one page for one arrival at the top"
    );
}

#[test]
fn a_thread_keeps_its_place_when_the_wheel_reached_the_top() {
    let mut runtime = scene("turns-older");
    to_the_top(&mut runtime);
    stays_when_a_page_comes(&mut runtime);
    // Going up again asks for the next page, and that one leaves the place too.
    let so_far = asked(&runtime);
    to_the_top(&mut runtime);
    assert!(asked(&runtime) > so_far);
    let before = top(&runtime, "older-0");
    older_page(&mut runtime, "oldest");
    let after = top(&runtime, "older-0");
    assert!((after - before).abs() < 1.0, "{before} became {after}");
}

#[test]
fn the_rows_in_sight_are_known_at_once_when_a_page_comes_before_them() {
    let mut runtime = scene("turns-older");
    runtime.wheel(OVER.0, OVER.1, 900.0);
    drawn(&mut runtime);
    let before = main_of(&runtime).navigate.seen.clone();
    assert!(before.start > 0 && !before.is_empty(), "{before:?}");
    // Twenty messages, each a row, before the list has said anything of them.
    let mut at_once = 0..0;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_at_once(with_older(main.view.clone()));
        at_once = main.navigate.seen.clone();
    });
    assert_eq!(at_once, before.start + 20..before.end + 20);
    drawn(&mut runtime);
    assert_eq!(main_of(&runtime).navigate.seen, at_once, "the list agrees");
}

#[test]
fn a_thread_keeps_its_place_at_a_larger_text_size() {
    let mut runtime = scene("turns-older");
    runtime.state.set_look("fontSizeInterface", json!(20));
    drawn(&mut runtime);
    to_the_top(&mut runtime);
    stays_when_a_page_comes(&mut runtime);
}

#[test]
fn a_thread_keeps_its_place_when_home_reached_the_top() {
    let mut runtime = scene("turns-older");
    runtime.update(|_, tx| tx.blur());
    runtime.pointer_move(OVER.0, OVER.1);
    runtime.key(KeyEvent::from(Key::Home));
    drawn(&mut runtime);
    stays_when_a_page_comes(&mut runtime);
}

#[test]
fn a_thread_keeps_its_place_when_page_up_reached_the_top() {
    let mut runtime = scene("turns-older");
    runtime.update(|_, tx| tx.blur());
    runtime.pointer_move(OVER.0, OVER.1);
    for _ in 0..40 {
        if runtime.find("earlier").is_some() {
            break;
        }
        runtime.key(KeyEvent::from(Key::PageUp));
        drawn(&mut runtime);
    }
    // The rest of the way to the top.
    runtime.key(KeyEvent::from(Key::PageUp));
    drawn(&mut runtime);
    stays_when_a_page_comes(&mut runtime);
}

#[test]
fn a_thread_stays_at_its_end_while_a_page_comes_and_the_answer_grows() {
    let mut runtime = scene("turns-older");
    drawn(&mut runtime);
    assert!(
        runtime.find("to-end").is_none(),
        "a thread opens at its end"
    );
    let low = top(&runtime, "answer-39");
    older_page(&mut runtime, "older");
    assert!(runtime.find("to-end").is_none());
    assert!((top(&runtime, "answer-39") - low).abs() < 1.0);
    view(&mut runtime, |thread| {
        let mut items = thread.items.to_vec();
        let mut more = (**items.last().expect("an answer")).clone();
        more.id = "answer-more".into();
        more.message = Some(more.id.clone());
        items.push(Arc::new(more));
        thread.items = items.into();
    });
    assert!(runtime.find("to-end").is_none(), "the view follows");
    assert!(runtime.find("answer-more").is_some());
}

#[test]
fn a_thread_shorter_than_the_window_stays_at_its_end_as_its_pages_come() {
    let mut runtime = scene("turns-older");
    view(&mut runtime, |thread| {
        let items = thread.items[thread.items.len() - 2..].to_vec();
        thread.items = items.into();
    });
    assert!(
        asked(&runtime) > 0,
        "a first page that fills no window is followed"
    );
    older_page(&mut runtime, "older");
    assert!(runtime.find("to-end").is_none(), "still at the end");
    assert!(runtime.find("answer-39").is_some());
}

#[test]
fn a_thread_keeps_its_place_after_going_to_its_first_message() {
    let mut runtime = scene("turns-older");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_turn(0);
        talia_native::navigate_view::show(main, tx);
    });
    drawn(&mut runtime);
    stays_when_a_page_comes(&mut runtime);
}

#[test]
fn a_thread_loads_earlier_messages_by_a_press_and_by_return() {
    let mut runtime = scene("turns-older");
    to_the_top(&mut runtime);
    let so_far = asked(&runtime);
    let (x, y) = runtime.find("earlier").expect("the row");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(asked(&runtime), so_far + 1);
    runtime.update(|_, tx| tx.focus("earlier", true));
    settle(&mut runtime);
    let mut on = None;
    runtime.update(|_, tx| on = tx.focused().map(str::to_owned));
    assert_eq!(on.as_deref(), Some("earlier"), "the keyboard is on the row");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(asked(&runtime), so_far + 2);
}

/// How far the end of the last answer is above the lower edge of the conversation; under zero it
/// is out of sight.
fn room_under(runtime: &Runtime<App>) -> f32 {
    let elements = runtime.elements();
    let rect = |key: &str| {
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let ([_, top, _, height], last) = (rect("timeline"), rect("answer-39"));
    top + height - (last[1] + last[3])
}

#[test]
fn a_thread_at_its_end_stays_there_when_something_opens_beside_it() {
    for near in [false, true] {
        for what in ["terminal", "file", "thread"] {
            let mut runtime = scene("turns");
            drawn(&mut runtime);
            if near {
                runtime.wheel(OVER.0, OVER.1, 900.0);
                drawn(&mut runtime);
                runtime.wheel(OVER.0, OVER.1, -880.0);
                drawn(&mut runtime);
            }
            let before = room_under(&runtime);
            runtime.update(|app, _| {
                let main = app.main_mut().expect("the main screen");
                match what {
                    "terminal" => main.new_terminal(),
                    "file" => main.open_surface(Surface::File("src/signal.rs".into())),
                    _ => {
                        let own = main.thread_id().expect("a thread").to_owned();
                        let threads = &main.view.shell.threads;
                        let other = threads.iter().find(|one| one.id != own);
                        let other = other.expect("another").id.clone();
                        main.open_beside(&other, Direction::Right);
                    }
                }
            });
            for _ in 0..3 {
                runtime.frame(FRAME);
            }
            let (soon, _) = (room_under(&runtime), drawn(&mut runtime));
            let after = room_under(&runtime);
            let told = format!("{what}, near {near}: {before} was {soon} and became {after}");
            assert!((0.0..80.0).contains(&soon), "{told}");
            assert!((0.0..80.0).contains(&after), "{told}");
        }
    }
}

/// The conversation is narrower in the first picture with a side panel, and as wide again in the
/// first without it. The message at its top edge stays there, however its words are broken.
#[test]
fn the_message_that_is_read_stays_when_a_side_panel_opens_and_closes() {
    for (size, up) in [((1440.0, 900.0), 1_500.0), ((1100.0, 800.0), 1_900.0)] {
        let mut runtime = crate::scene_in("turns", size, || talia_native::scenes::NOW);
        drawn(&mut runtime);
        runtime.wheel(OVER.0, OVER.1, up);
        drawn(&mut runtime);
        let timeline = |runtime: &Runtime<App>| {
            let mut all = runtime.elements().into_iter();
            let found = all.find(|one| !one.exiting && one.key.as_deref() == Some("timeline"));
            found.expect("the conversation").rect
        };
        let [_, edge, wide, _] = timeline(&runtime);
        let read = { runtime.elements().into_iter() }.find(|one| {
            let key = one.key.as_deref().unwrap_or_default();
            let message = key.starts_with("answer-") || key.starts_with("ask-");
            message && one.rect[1] <= edge && one.rect[1] + one.rect[3] > edge
        });
        let read = read.expect("a message at the edge");
        let (row, before) = (read.key.expect("its key"), read.rect[1]);
        for opens in [true, false] {
            let (key, mods) = (Key::Command('d'), crate::keyboard::primary());
            runtime.key(KeyEvent { key, mods });
            runtime.frame(FRAME);
            assert_eq!(timeline(&runtime)[2] < wide, opens, "{size:?}");
            let soon = top(&runtime, &row);
            drawn(&mut runtime);
            let after = top(&runtime, &row);
            for now in [soon, after] {
                assert!((now - before).abs() < 1.0, "{row}: {before} became {now}");
            }
        }
    }
}

/// An answer longer than the window, read in its middle: the paragraph at the top edge stays where
/// it is, in the first picture already, when the conversation gets narrower or wider,
/// by a panel, a second pane or with the window, and also while another answer is written below.
#[test]
fn the_paragraph_that_is_read_stays_when_the_width_changes() {
    let narrower = [1300.0, 1100.0, 900.0, 1100.0, 1300.0, 1440.0];
    reads_on_at((1440.0, 900.0), &narrower);
    // With fewer lines it goes out of sight, and is there again.
    reads_on_at((900.0, 900.0), &[1100.0, 1440.0, 1100.0, 900.0]);
}

fn reads_on_at(size: (f32, f32), widths: &[f32]) {
    let mut runtime = crate::scene_in("turns", size, || talia_native::scenes::NOW);
    view(&mut runtime, |thread| {
        let mut items = thread.items.to_vec();
        let answer = { items.iter_mut() }.rfind(|one| one.id == "answer-38");
        let words = "The light is seen from the quay and from the ferry when the fog is thin. ";
        let parts = (1..=40).map(|n| format!("Mark {n}. {}", words.repeat(2 + n % 4)));
        Arc::make_mut(answer.expect("the answer")).kind = Kind::Assistant {
            text: parts.collect::<Vec<_>>().join("\n\n"),
            streaming: false,
        };
        thread.items = items.into();
    });
    let marks = |runtime: &Runtime<App>| -> Vec<(String, [f32; 4])> {
        let all = runtime.elements().into_iter().filter(|one| !one.exiting);
        all.filter_map(|one| {
            let mark = one
                .text?
                .strip_prefix("Mark ")?
                .split_once('.')?
                .0
                .to_owned();
            Some((mark, one.rect))
        })
        .collect()
    };
    let timeline = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| !one.exiting && one.key.as_deref() == Some("timeline"));
        found.expect("the conversation").rect
    };
    let [_, edge, wide, _] = timeline(&runtime);
    // Up until a paragraph of its middle stands across the top edge.
    let first = |runtime: &Runtime<App>| {
        let mut all = marks(runtime).into_iter();
        all.find(|(_, at)| at[1] < edge - 20.0 && at[1] + at[3] > edge + 20.0)
    };
    let middle = |(mark, _): &(String, _)| (10..30).contains(&mark.parse().unwrap_or(0));
    for _ in 0..60 {
        if first(&runtime).is_some_and(|one| middle(&one)) {
            break;
        }
        runtime.wheel(OVER.0, OVER.1, 170.0);
        drawn(&mut runtime);
    }
    let (read, before) = first(&runtime).filter(middle).expect("the middle of it");
    let stays = |runtime: &Runtime<App>, what: &str| {
        let now = marks(runtime).into_iter().find(|(mark, _)| *mark == read);
        let now = now
            .unwrap_or_else(|| panic!("{what}: mark {read} is gone"))
            .1[1];
        let told = format!("{what}: mark {read} at {} is at {now}", before[1]);
        assert!((now - before[1]).abs() < 1.0, "{told}");
    };
    for opens in [true, false] {
        let (key, mods) = (Key::Command('d'), crate::keyboard::primary());
        runtime.key(KeyEvent { key, mods });
        runtime.frame(FRAME);
        assert!(timeline(&runtime)[2] < wide || !opens);
        stays(&runtime, if opens { "opens" } else { "closes" });
        drawn(&mut runtime);
        stays(&runtime, "a while after");
    }
    // A second pane by the menu of a thread in the list, and away again with its tab.
    if size.0 > 1_000.0 {
        let other = {
            let main = main_of(&runtime);
            let own = main.thread_id();
            let mut drawn = runtime.elements().into_iter().filter(|one| !one.exiting);
            let row = drawn.find_map(|one| {
                let of = one.path.strip_suffix("/card")?;
                let id = of.rsplit('/').next()?.split('~').next()?;
                let listed = { main.view.shell.threads.iter() }.any(|thread| thread.id == id);
                (listed && Some(id) != own).then_some(one.rect)
            });
            row.expect("another thread in the list")
        };
        let (x, y) = (other[0] + other[2] / 2.0, other[1] + other[3] / 2.0);
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        drawn(&mut runtime);
        // Not `click`: it lands all that moves first, and with it the conversation at its end.
        let (x, y) = { runtime.find("thread-menu-open-to-the-side") }.expect("the menu's item");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(FRAME);
        assert!(timeline(&runtime)[2] < wide - 100.0);
        stays(&runtime, "a second pane opens");
        drawn(&mut runtime);
        stays(&runtime, "a while after the second pane");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let tab = main.tab_pane().and_then(|pane| pane.active.clone());
            main.close_tab(&tab.expect("its tab"));
        });
        runtime.frame(FRAME);
        assert!((timeline(&runtime)[2] - wide).abs() < 1.0);
        stays(&runtime, "the second pane closes");
        drawn(&mut runtime);
        stays(&runtime, "a while after it");
    }
    for &width in widths {
        runtime.set_viewport((width, size.1), 1.0);
        runtime.frame(FRAME);
        stays(&runtime, &format!("{width} wide"));
        drawn(&mut runtime);
        stays(&runtime, &format!("{width} wide, a while after"));
    }
    view(&mut runtime, |thread| {
        let mut items = thread.items.to_vec();
        let answer = items.iter_mut().rfind(|one| one.id == "answer-39");
        Arc::make_mut(answer.expect("the answer")).kind = Kind::Assistant {
            text: "And more of it. ".repeat(200),
            streaming: true,
        };
        thread.items = items.into();
    });
    runtime.frame(FRAME);
    stays(&runtime, "while another is written");
    drawn(&mut runtime);
    stays(&runtime, "a while after that");
}

/// The last answer of the scene `turns`, so long that another width gives it many lines more.
fn long_last(runtime: &mut Runtime<App>, words: usize) {
    view(runtime, |thread| {
        let mut items = thread.items.to_vec();
        let answer = items.iter_mut().rfind(|one| one.id == "answer-39");
        Arc::make_mut(answer.expect("the answer")).kind = Kind::Assistant {
            text: "And more of it. ".repeat(words),
            streaming: true,
        };
        thread.items = items.into();
    });
}

/// Twenty points above the end is still at the end: also while the window, or the divider beside
/// the conversation, is dragged and every frame has another width.
#[test]
fn a_thread_near_its_end_stays_there_while_the_width_is_dragged() {
    for near in [false, true] {
        let size = (820.0, 900.0);
        let mut runtime = crate::scene_in("turns", size, || talia_native::scenes::NOW);
        long_last(&mut runtime, 600);
        let end = room_under(&runtime);
        if near {
            runtime.wheel(400.0, OVER.1, 900.0);
            drawn(&mut runtime);
            runtime.wheel(400.0, OVER.1, -880.0);
            drawn(&mut runtime);
            let above = end - room_under(&runtime);
            assert!((1.0..40.0).contains(&above), "{above} above its end");
        }
        for ways in [-25.0, 25.0] {
            let from = if ways < 0.0 { size.0 } else { size.0 - 300.0 };
            for step in 1_u8..=12 {
                runtime.set_viewport((from + ways * f32::from(step), size.1), 1.0);
                runtime.frame(FRAME);
            }
            drawn(&mut runtime);
            let now = room_under(&runtime);
            assert!((now - end).abs() < 41.0, "near {near}: {end} became {now}");
        }
        long_last(&mut runtime, 700);
        let now = room_under(&runtime);
        assert!((now - end).abs() < 41.0, "near {near}, more: {end}, {now}");
    }
}

/// On the way to its end, as after sending from further up, a panel opens: it arrives.
#[test]
fn a_thread_that_runs_to_its_end_gets_there_when_a_panel_opens_meanwhile() {
    let mut runtime = crate::scene_in("turns", (1100.0, 900.0), || talia_native::scenes::NOW);
    long_last(&mut runtime, 300);
    let end = room_under(&runtime);
    runtime.wheel(OVER.0, OVER.1, 1_500.0);
    drawn(&mut runtime);
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_end();
        talia_native::navigate_view::show(main, tx);
        tx.animated();
    });
    for _ in 0..4 {
        runtime.frame(FRAME);
    }
    let soon = room_under(&runtime);
    assert!(soon < end - 100.0, "still on its way: {soon}");
    let (key, mods) = (Key::Command('d'), crate::keyboard::primary());
    runtime.key(KeyEvent { key, mods });
    drawn(&mut runtime);
    let now = room_under(&runtime);
    assert!((now - end).abs() < 1.0, "{end} became {now}");
}

/// The steps of an opened group scroll in a room of their own. Where that lies across the top edge,
/// neither the room nor what is read in it moves.
#[test]
fn an_opened_group_at_the_top_edge_stays_when_a_side_panel_opens_and_closes() {
    let size = (1440.0, 900.0);
    let mut runtime = crate::scene_in("long-group", size, || talia_native::scenes::NOW);
    view(&mut runtime, |thread| {
        let mut items = thread.items.to_vec();
        let answer = items.iter_mut().rfind(|one| one.id == "done");
        Arc::make_mut(answer.expect("the answer")).kind = Kind::Assistant {
            text: "All thirty months are drawn. ".repeat(300),
            streaming: false,
        };
        thread.items = items.into();
    });
    let places = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let mut live = all.iter().filter(|one| !one.exiting);
        let timeline = { live.clone() }.find(|one| one.key.as_deref() == Some("timeline"));
        let room = { live.clone() }.find(|one| one.label.as_deref() == Some("Tool calls"));
        let steps = live.find(|one| one.key.as_deref() == Some("steps"));
        let edge = timeline.expect("the conversation").rect[1];
        let room = room.map(|room| [room.rect[1], room.rect[1] + room.rect[3]]);
        (edge, room, steps.map(|steps| steps.rect[1]))
    };
    let across = |runtime: &Runtime<App>| {
        let (edge, room, _) = places(runtime);
        room.is_some_and(|[top, bottom]| top < edge - 60.0 && bottom > edge + 100.0)
    };
    runtime.wheel(OVER.0, OVER.1, 100_000.0);
    drawn(&mut runtime);
    // Under the room, which would take the wheel.
    for _ in 0..60 {
        if across(&runtime) {
            break;
        }
        runtime.wheel(OVER.0, 700.0, -30.0);
        drawn(&mut runtime);
    }
    assert!(across(&runtime), "{:?}", places(&runtime));
    let (_, room, steps) = places(&runtime);
    for opens in [true, false] {
        let (key, mods) = (Key::Command('d'), crate::keyboard::primary());
        runtime.key(KeyEvent { key, mods });
        for soon in [true, false] {
            if soon {
                runtime.frame(FRAME);
            } else {
                drawn(&mut runtime);
            }
            let (_, now, inside) = places(&runtime);
            let told =
                format!("opens {opens}, soon {soon}: {room:?} {steps:?}, {now:?} {inside:?}");
            let (now, room) = (now.expect("the room"), room.expect("the room"));
            assert!((now[0] - room[0]).abs() < 1.0, "{told}");
            let (inside, steps) = (inside.expect("the steps"), steps.expect("the steps"));
            assert!((inside - steps).abs() < 1.0, "{told}");
        }
    }
}

/// Goes to another thread and comes back, as by a press on the list: `comes` is the thread as the
/// server then sends it.
fn away_and_back(runtime: &mut Runtime<App>, comes: impl FnOnce(&mut ThreadView)) {
    let main = main_of(runtime);
    let id = main.thread_id().expect("a thread").to_owned();
    let mut there = main.view.clone();
    let other = there.shell.threads.iter().find(|one| one.id != id);
    let other = other.expect("another").id.clone();
    let mut thread = there.thread.as_deref().expect("a thread").clone();
    comes(&mut thread);
    let mut elsewhere = there.clone();
    elsewhere.thread = None;
    there.thread = Some(Arc::new(thread));
    for (id, view) in [(&*other, elsewhere), (&*id, there)] {
        runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread(id));
        settle(runtime);
        sent(runtime, view);
    }
}

/// The client's next view comes, and what it leads to is done.
fn sent(runtime: &mut Runtime<App>, view: View) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.show(view, tx);
        talia_native::navigate_view::show(main, tx);
    });
    drawn(runtime);
}

/// The answer in the middle of what is in sight, and where it starts.
fn reads(runtime: &Runtime<App>) -> (String, f32) {
    let found = runtime.elements().into_iter().find(|one| {
        let answer = { one.key.as_deref() }.is_some_and(|key| key.starts_with("answer-"));
        answer && (200.0..600.0).contains(&one.rect[1])
    });
    let found = found.expect("an answer in sight");
    (found.key.clone().expect("its key"), found.rect[1])
}

#[test]
fn a_thread_opens_again_where_it_was_left() {
    let mut runtime = scene("turns-older");
    drawn(&mut runtime);
    away_and_back(&mut runtime, |_| ());
    assert!(runtime.find("to-end").is_none(), "left at its end");

    runtime.wheel(OVER.0, OVER.1, 1_500.0);
    drawn(&mut runtime);
    let (row, before) = reads(&runtime);
    away_and_back(&mut runtime, |_| ());
    let after = top(&runtime, &row);
    assert!(
        (after - before).abs() < 1.0,
        "{row}: {before} became {after}"
    );
}

#[test]
fn a_new_tab_over_a_thread_leaves_its_place() {
    let mut runtime = scene("turns-older");
    drawn(&mut runtime);
    runtime.wheel(OVER.0, OVER.1, 1_500.0);
    drawn(&mut runtime);
    let (row, before) = reads(&runtime);
    let id = main_of(&runtime).thread_id().expect("a thread").to_owned();
    runtime.update(|app, _| app.main_mut().expect("the main screen").new_tab());
    drawn(&mut runtime);
    assert!(runtime.find(&row).is_none(), "the new tab is in its place");
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread(&id));
    let view = main_of(&runtime).view.clone();
    sent(&mut runtime, view);
    let after = top(&runtime, &row);
    assert!(
        (after - before).abs() < 1.0,
        "{row}: {before} became {after}"
    );
}

#[test]
fn a_thread_loads_the_pages_again_that_it_was_left_in() {
    let mut runtime = scene("turns-older");
    drawn(&mut runtime);
    runtime.wheel(OVER.0, OVER.1, 1_500.0);
    drawn(&mut runtime);
    let (row, before) = reads(&runtime);
    let so_far = asked(&runtime);
    let whole = main_of(&runtime).thread().expect("a thread").items.clone();
    away_and_back(&mut runtime, |thread| {
        thread.items = thread.items[thread.items.len() - 2..].into();
    });
    assert!(runtime.find(&row).is_none(), "its page is not there yet");
    assert!(asked(&runtime) > so_far, "the page before is asked for");
    let mut view = main_of(&runtime).view.clone();
    let mut thread = view.thread.as_deref().expect("a thread").clone();
    thread.items = whole;
    view.thread = Some(Arc::new(thread));
    sent(&mut runtime, view);
    let after = top(&runtime, &row);
    assert!(
        (after - before).abs() < 1.0,
        "{row}: {before} became {after}"
    );
}

/// Not by `click`: that settles the window first, which takes every conversation to its end.
/// `before` looks once more when the pointer is there.
fn press_card(runtime: &mut Runtime<App>, id: &str, before: impl FnOnce(&Runtime<App>)) {
    let [x, y, width, height] = card(runtime, id).0;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    before(runtime);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

/// One that is loaded ahead is there as its row is pressed, and the conversation stands where the
/// reader left the one before.
#[test]
fn a_thread_that_was_there_before_it_was_opened_shows_its_end_in_its_first_picture() {
    for loaded in [true, false] {
        let mut runtime = scene("turns");
        // The pane is one of the layout from here on, as in the app.
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let own = main.thread_id().expect("a thread").to_owned();
            main.open_thread(&own);
        });
        drawn(&mut runtime);
        let main = main_of(&runtime);
        let pane = main.scroll_key();
        let own = main.thread_id().expect("a thread");
        let mut threads = main.view.shell.threads.iter();
        let other = threads
            .find(|one| one.id != own && runtime.find(&format!("{}/card", one.id)).is_some())
            .expect("another with a card");
        let other = other.id.clone();
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        thread.id.clone_from(&other);
        let mut ahead = |loaded: bool| {
            thread.loaded = loaded;
            let one = Beside {
                thread: Arc::new(thread.clone()),
                changes: None,
                no_repository: false,
                details: Arc::default(),
            };
            view.beside = Arc::new([(other.clone(), one)].into());
            view.clone()
        };
        let (first, then) = (ahead(loaded), ahead(true));
        sent(&mut runtime, first);
        to_the_top(&mut runtime);
        assert!(top(&runtime, "ask-0") > 0.0, "not scrolled up");
        press_card(&mut runtime, &other, |runtime| {
            assert!(top(runtime, "ask-0") > 0.0, "it moved before the press");
        });
        assert_eq!(main_of(&runtime).thread_id(), Some(&*other));
        assert_eq!(main_of(&runtime).scroll_key(), pane, "in another pane");
        if !loaded {
            sent(&mut runtime, then);
        }
        let soon = room_under(&runtime);
        assert!((0.0..80.0).contains(&soon), "loaded {loaded}: {soon}");
        drawn(&mut runtime);
        let after = room_under(&runtime);
        assert!((0.0..80.0).contains(&after), "loaded {loaded}: {after}");
    }
}

/// Two conversations beside each other: a thread that opens in one of them is at its end at once,
/// and the reader of the other one stays where they are.
#[test]
fn a_thread_that_opens_leaves_the_conversation_beside_it_where_it_is() {
    for ahead in [false, true] {
        let mut runtime = scene("turns");
        let mut view = main_of(&runtime).view.clone();
        let long = view.thread.clone().expect("a thread");
        let of = |id: &str| {
            let mut thread = (*long).clone();
            id.clone_into(&mut thread.id);
            Arc::new(thread)
        };
        let beside = |ids: &[&str]| {
            let one = |id: &&str| {
                let one = Beside {
                    thread: of(id),
                    changes: None,
                    no_repository: false,
                    details: Arc::default(),
                };
                ((*id).to_owned(), one)
            };
            Arc::new(ids.iter().map(one).collect())
        };
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_row("t1");
            let left = main.pane();
            main.open_beside("t4", Direction::Right);
            main.focus_pane(left);
        });
        view.beside = beside(if ahead { &["t4", "t3"] } else { &["t4"] });
        sent(&mut runtime, view.clone());

        let panes = main_of(&runtime).panes();
        let [left, right] = panes[..] else {
            panic!("{panes:?}");
        };
        let place = |runtime: &Runtime<App>, pane, row: &str| {
            let path = inside(runtime, pane, row);
            let all = runtime.elements();
            { all.iter() }
                .find(|one| *one.path == *path)
                .expect("it")
                .rect
        };
        let [x, y, width, height] = place(&runtime, right, "timeline");
        runtime.wheel(x + width / 2.0, y + height / 2.0, 100_000.0);
        drawn(&mut runtime);
        let reads = place(&runtime, right, "ask-0")[1];
        press_card(&mut runtime, "t3", |runtime| {
            assert_eq!(place(runtime, right, "ask-0")[1], reads, "before the press");
        });
        if !ahead {
            view.thread = Some(of("t3"));
            sent(&mut runtime, view);
        }
        for _ in 0..2 {
            let main = main_of(&runtime);
            assert_eq!(main.thread_id(), Some("t3"), "ahead {ahead}");
            assert_eq!(main.pane(), left, "ahead {ahead}");
            let now = place(&runtime, right, "ask-0")[1];
            assert!((now - reads).abs() < 1.0, "ahead {ahead}: {reads}, {now}");
            // The other one is at its end.
            let ([_, top, _, height], last) = (
                place(&runtime, left, "timeline"),
                place(&runtime, left, "answer-39"),
            );
            let room = top + height - (last[1] + last[3]);
            assert!((0.0..80.0).contains(&room), "ahead {ahead}: {room}");
            drawn(&mut runtime);
        }
    }
}
