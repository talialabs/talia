//! Nothing that comes under the pointer lies over words: every control of every screen that is not
//! seen at rest is brought up, and the boxes that are drawn then are held against the words'.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes, settings_scenes};

use crate::walk::{STACK, screens};
use crate::window::main_of;
use crate::{goes_on, later, scene, scene_in, scene_timed, settle};

/// A list as narrow as it gets.
const NARROW: (f32, f32) = (800.0, 860.0);

/// Less than this is the room beside a letter: the "+" of a line in a diff begins there, where the
/// web app has it, and its number is whole.
const TOUCHES: f32 = 2.5;

/// What takes the place of words, which are gone while it is there. As in the web app: how old or
/// how far a thread is, "Draft", a count, a pull request's age. All of it is read without the pointer.
/// A key of it, or how one begins (with ":" at the end) or ends (with "-" at the start).
const TAKES_THE_PLACE: [&str; 9] = [
    "row-snooze",
    "row-settle",
    "row-discard",
    "row-back",
    "draft-discard",
    "folder-new",
    "pull-need:",
    "-menu-trigger",
    // A tab's cross, in the place of its sign.
    "close",
];

/// Over a picture or a page, on purpose: there is no place beside it, and it goes with the pointer.
const OVER_A_PICTURE: [&str; 3] = ["enlarge", "float-dock", "float-close"];

fn is_seen(one: &ElementInfo) -> bool {
    one.opacity > 0.1 && !one.exiting
}

fn comes_with_the_pointer(one: &ElementInfo) -> bool {
    let [_, _, width, height] = one.visible;
    ["button", "menuitem", "link", "checkbox"].contains(&one.role)
        && one.opacity < 0.05
        && !one.exiting
        && !one.inert
        && !one.disabled
        && width > 0.0
        && height > 0.0
}

/// Where the letters are, as far as they are in sight.
fn letters(one: &ElementInfo) -> [f32; 4] {
    let [x, y, width, height] = one.visible;
    let text = one.text_size.map_or(width, |[wide, _]| wide);
    // The box of words at the end or in the middle of a place is as wide as they are.
    [x, y, width.min(text), height]
}

fn common([ax, ay, aw, ah]: [f32; 4], [bx, by, bw, bh]: [f32; 4]) -> bool {
    let wide = (ax + aw).min(bx + bw) - ax.max(bx);
    let high = (ay + ah).min(by + bh) - ay.max(by);
    wide > TOUCHES && high > TOUCHES
}

fn is_one_of(control: &ElementInfo, all: &[&str]) -> bool {
    let steps = control.path.split('/');
    let mut last = steps.rev().take(2);
    last.any(|step| {
        // So a key is written that has a sign of its own in it.
        let step = step.trim_start_matches("#!");
        all.iter().any(|one| match one {
            one if one.ends_with(':') => step.starts_with(one),
            one if one.starts_with('-') => step.ends_with(one),
            one => step == *one,
        })
    })
}

/// The words that `control` lies over, or that are gone from under it.
fn lies_over(before: &[ElementInfo], now: &[ElementInfo], control: &ElementInfo) -> Vec<String> {
    let within = format!("{}/", control.path);
    // A page of code is one text with room of its own for what stands between its lines.
    let words = now.iter().filter(|one| {
        let page = one.role == "textbox" && one.rect[3] > 48.0;
        one.text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
            && !page
            && !one.path.starts_with(&within)
            && common(letters(one), control.visible)
    });
    let gone = |one: &ElementInfo| {
        let was = before.iter().find(|was| was.path == one.path);
        was.is_some_and(is_seen) && !is_one_of(control, &TAKES_THE_PLACE)
    };
    words
        .filter_map(|one| {
            let how = match is_seen(one) {
                true => "lies over",
                false if gone(one) => "puts away",
                false => return None,
            };
            let text = one.text.as_deref().unwrap_or_default();
            let text: String = text.chars().take(40).collect();
            Some(format!("{how} {text:?} at {:?}", one.rect))
        })
        .collect()
}

/// The keys on the way to it without what names one row of many.
fn kind(control: &ElementInfo) -> String {
    let steps = control.path.split('/').map(|step| {
        let step = step.split(':').next().unwrap_or_default();
        if step.contains(|letter: char| letter.is_ascii_digit()) {
            "*"
        } else {
            step
        }
    });
    steps.collect::<Vec<_>>().join("/")
}

/// How often each kind was tried without being seen. None: it was seen.
type Known = Mutex<BTreeMap<String, Option<usize>>>;

/// One that something covers wherever it is looked for is given up after so many screens.
const TRIES: usize = 8;

/// Brings up what the pointer brings up on this screen, each kind until it was seen once. How many were
/// seen, and what is wrong.
fn look(runtime: &mut Runtime<App>, screen: &str, known: &Known) -> (usize, Vec<String>) {
    let before = runtime.elements();
    let (mut seen, mut wrong) = (0, Vec::new());
    for control in before.iter().filter(|one| comes_with_the_pointer(one)) {
        let kind = kind(control);
        let tried = { known.lock().expect("no look fails while it holds this") }
            .get(&kind)
            .copied();
        let new = tried.is_none_or(|tries| tries.is_some_and(|tries| tries < TRIES));
        if !new || is_one_of(control, &OVER_A_PICTURE) {
            continue;
        }
        let [x, y, width, height] = control.visible;
        runtime.pointer_move(x + width / 2.0, y + height / 2.0);
        settle(runtime);
        let now = runtime.elements();
        let shown = now.iter().find(|one| one.path == control.path);
        // Something else lies over it, or it went with what the pointer did.
        if let Some(shown) = shown.filter(|one| is_seen(one)) {
            seen += 1;
            { known.lock().expect("no look fails while it holds this") }.insert(kind, None);
            let over = lies_over(&before, &now, shown);
            wrong.extend({ over.iter() }.map(|over| format!("{screen}: {} {over}", shown.path)));
        } else {
            let mut known = known.lock().expect("no look fails while it holds this");
            // Another screen may have shown it meanwhile.
            if let Some(tries) = known.entry(kind).or_insert(Some(0)) {
                *tries += 1;
            }
        }
        runtime.pointer_leave();
        settle(runtime);
    }
    (seen, wrong)
}

fn look_at(screens: impl Iterator<Item = &'static str>) {
    let known = &Mutex::new(BTreeMap::new());
    let left = &Mutex::new(screens.collect::<Vec<_>>().into_iter());
    let next = || {
        left.lock()
            .expect("nothing fails while it holds this")
            .next()
    };
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let (seen, wrong) = std::thread::scope(|scope| {
        let workers: Vec<_> = { 0..cores }
            .map(|_| {
                let worker = std::thread::Builder::new().stack_size(STACK);
                let work = move || {
                    let looks = std::iter::from_fn(next)
                        .map(|screen| look(&mut scene(screen), screen, known));
                    looks.fold((0, Vec::new()), |mut all, (seen, wrong)| {
                        all.0 += seen;
                        all.1.extend(wrong);
                        all
                    })
                };
                worker.spawn_scoped(scope, work).expect("a thread")
            })
            .collect();
        let looks = workers
            .into_iter()
            .map(|one| one.join().expect("the looks of a core"));
        looks.fold((0, Vec::new()), |mut all, (seen, wrong)| {
            all.0 += seen;
            all.1.extend(wrong);
            all
        })
    });
    println!("{seen} kinds of controls came with the pointer");
    assert!(seen > 20, "only {seen} were seen");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn what_comes_with_the_pointer_lies_over_no_words_part_1() {
    look_at(screens().step_by(2));
}

#[test]
fn what_comes_with_the_pointer_lies_over_no_words_part_2() {
    look_at(screens().skip(1).step_by(2));
}

#[test]
fn nor_in_a_narrow_list_with_long_names() {
    let mut wrong = Vec::new();
    for screen in [
        "tools",
        "thread-groups",
        "four-agents",
        "short-list",
        "folders",
    ] {
        if !screens().any(|one| one == screen) {
            wrong.push(format!("no scene {screen}"));
            continue;
        }
        let mut runtime = scene_in(screen, NARROW, || scenes::NOW);
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        for row in &mut Arc::make_mut(&mut view.shell).threads {
            let row = Arc::make_mut(row);
            row.title = format!("{} and everything that belongs to it", row.title);
            row.project = format!("{} of the northern harbours", row.project);
        }
        main.show_at_once(view);
        settle(&mut runtime);
        let (seen, over) = look(&mut runtime, screen, &Mutex::new(BTreeMap::new()));
        assert!(seen > 2, "only {seen} were seen in {screen}");
        wrong.extend(over);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const HIDE: &str = "hide-limit:claudeAgent:session:Session";

fn found(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| !one.exiting && one.key.as_deref() == Some(key));
    one.unwrap_or_else(|| panic!("no {key}"))
}

/// The words of the warning, where they are and how strong.
fn warned(runtime: &Runtime<App>) -> Vec<(String, [f32; 4], f32)> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.contains("/low-limit-row/"))
        .filter_map(|one| {
            assert!(!one.text_cut, "{:?} is cut", one.text);
            Some((one.text?, one.rect, one.opacity))
        })
        .collect()
}

#[test]
fn the_warning_of_a_low_limit_is_read_also_with_the_pointer_or_the_keyboard_on_its_cross() {
    for screen in ["limits-low", "limits-low-dark"] {
        for size in [NARROW, SIZE] {
            let mut runtime = scene_in(screen, size, || scenes::NOW);
            let rest = warned(&runtime);
            assert!(
                rest.iter().any(|(text, ..)| text == "14% · 1h 35m"),
                "{rest:?}"
            );
            assert_eq!(found(&runtime, HIDE).opacity, 0.0);
            let stands = |runtime: &Runtime<App>| {
                assert_eq!(warned(runtime), rest, "{screen} {size:?}");
                let cross = found(runtime, HIDE);
                assert!(cross.opacity > 0.9, "the cross shows");
                for (text, place, _) in &rest {
                    let [x, _, width, _] = *place;
                    assert!(x + width <= cross.rect[0], "{text:?} ends before the cross");
                }
            };
            let [x, y, width, height] = found(&runtime, HIDE).rect;
            runtime.pointer_move(x + width / 2.0, y + height / 2.0);
            settle(&mut runtime);
            stands(&runtime);
            runtime.pointer_leave();
            settle(&mut runtime);
            runtime.focus_by_role("button", "Hide until it resets");
            settle(&mut runtime);
            stands(&runtime);
        }
    }
}

/// Where the rows of the list and the headings of its shelves are.
fn rows(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.contains("/thread-list/") && !one.exiting)
        .filter(|one| one.role == "listitem" || one.role == "button")
        .map(|one| (one.path, one.rect))
        .collect()
}

fn used(runtime: &mut Runtime<App>, session: u8) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&settings_scenes::config(session));
    });
    settle(runtime);
}

/// A thread list with the pointer at work in it, on a clock that the test moves, and where its
/// rows were before a limit got low and after that.
fn waits() -> (Runtime<App>, Vec<(String, [f32; 4])>) {
    let mut runtime = scene_timed("limits", goes_on);
    over(&mut runtime, 760.0);
    let before = rows(&runtime);
    used(&mut runtime, 86);
    assert!(runtime.find("low-limit").is_none(), "it waits");
    assert_eq!(rows(&runtime), before);
    (runtime, before)
}

fn over(runtime: &mut Runtime<App>, y: f32) {
    runtime.pointer_move(120.0, y);
    settle(runtime);
}

fn away(runtime: &mut Runtime<App>) {
    runtime.pointer_move(700.0, 400.0);
    settle(runtime);
}

/// The time goes by, and what the window is to be woken for by then wakes it.
fn passes(runtime: &mut Runtime<App>, seconds: f64) {
    later(seconds);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

#[test]
fn a_pointer_that_only_lies_there_does_not_keep_the_warning_away() {
    let (mut runtime, before) = waits();
    passes(&mut runtime, 4.0);
    assert!(runtime.find("low-limit").is_none(), "it may still press");
    over(&mut runtime, 761.0);
    passes(&mut runtime, 4.0);
    assert!(runtime.find("low-limit").is_none(), "it moved since");
    passes(&mut runtime, 1.5);
    assert!(runtime.find("low-limit").is_some());

    // Nor does its empty room stay for good.
    over(&mut runtime, 760.0);
    used(&mut runtime, 46);
    assert_ne!(rows(&runtime), before);
    passes(&mut runtime, 5.5);
    assert_eq!(rows(&runtime).len(), before.len());
    assert_eq!(rows(&runtime), before);
}

#[test]
fn a_key_says_that_the_pointer_is_left_alone() {
    let (mut runtime, _) = waits();
    runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
    passes(&mut runtime, 0.1);
    assert!(runtime.find("low-limit").is_some());
}

#[test]
fn a_window_that_is_left_shows_the_warning() {
    let (mut runtime, _) = waits();
    runtime.window_focus(false);
    settle(&mut runtime);
    assert!(runtime.find("low-limit").is_some());
}

#[test]
fn no_row_moves_under_its_open_menu() {
    let mut runtime = scene_timed("limits", goes_on);
    let row = { runtime.elements().into_iter() }
        .find(|one| one.role == "listitem" && one.path.contains("/threads/"))
        .expect("a row");
    let [x, y, width, height] = row.rect;
    runtime.secondary_down(x + width / 2.0, y + height / 2.0);
    runtime.secondary_up(x + width / 2.0, y + height / 2.0);
    settle(&mut runtime);
    let before = rows(&runtime);
    away(&mut runtime);
    used(&mut runtime, 86);
    passes(&mut runtime, 60.0);
    assert!(runtime.find("low-limit").is_none(), "the menu is open");
    assert_eq!(rows(&runtime), before);
    runtime.update(|app, _| app.main_mut().expect("the main screen").close_row_menu());
    settle(&mut runtime);
    assert!(runtime.find("low-limit").is_some());
}

#[test]
fn the_warning_neither_comes_nor_goes_while_the_pointer_is_on_the_list() {
    let mut runtime = scene("limits");
    assert!(main_of(&runtime).list_wanted() > 120.0);
    away(&mut runtime);
    let without = rows(&runtime);

    over(&mut runtime, 760.0);
    let pointed = rows(&runtime);
    used(&mut runtime, 86);
    assert!(runtime.find("low-limit").is_none(), "it waits");
    assert_eq!(rows(&runtime), pointed);
    away(&mut runtime);
    assert!(runtime.find("low-limit").is_some(), "now it is there");
    let with = rows(&runtime);
    assert_ne!(with, without, "the shelves made room");

    // It is over: the room stays, empty, until the pointer has left.
    over(&mut runtime, 760.0);
    used(&mut runtime, 46);
    assert!(runtime.find("low-limit").is_none());
    assert_eq!(rows(&runtime), with);
    away(&mut runtime);
    assert_eq!(rows(&runtime), without);

    // Put away with the cross: a second press there hits no row.
    used(&mut runtime, 86);
    let with = rows(&runtime);
    runtime.click(HIDE);
    settle(&mut runtime);
    assert!(runtime.find("low-limit").is_none());
    assert_eq!(rows(&runtime), with);
    away(&mut runtime);
    assert_eq!(rows(&runtime), without);
}
