//! What a person sees of a tooltip, on Rune's own clock.
//!
//! A button 40 by 20 stands 300 from the top of a window 400 by 600; another lies over where its
//! tooltip opens.

use rune::{App as Host, AppSpec, Cx, El, Env, Key, KeyEvent, Runtime, col, el, row};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::{Paint, tooltip};

struct Page {
    kit: Kit,
    menu: bool,
    above: u32,
}

const FRAME: f64 = 1.0 / 60.0;

fn view(page: &Page, cx: &mut Cx<Page>) -> El {
    let black = rune::Color::BLACK;
    let white = rune::Color::WHITE;
    cx.help_look(tooltip::look(Paint {
        kit: &page.kit,
        ground: white,
        raised: white,
        words: black,
        muted: black,
        line: black,
        edge: black,
        hover: black,
        input: black,
        red: black,
        styled: false,
    }));
    let button = |key: &'static str, words: &'static str| {
        el().key(key)
            .size(40.0, 20.0)
            .role("button")
            .label(words)
            .focusable(true)
            .help(words)
            .on_press(|_: &mut Page| {})
    };
    let above = el()
        .key("above")
        .w_full()
        .h(30.0)
        .role("button")
        .label("Above")
        .on_press(|page: &mut Page| page.above += 1);
    let row = row()
        .w_full()
        .justify_center()
        .gap(8.0)
        .child(button("archive", "Archive"))
        .child(button("settle", "Settle"));
    // What a menu lays over the window while it is open.
    let menu = page.menu.then(|| {
        el().key("menu")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .on_press(|page: &mut Page| page.menu = false)
    });
    col()
        .w_full()
        .h_full()
        .child(col().h(300.0).justify_end().child(above))
        .child(row)
        .children(menu)
}

fn open() -> Runtime<Page> {
    let spec = AppSpec::new("parts", (400.0, 600.0), || unreachable!(), view);
    let host = Host::new_with(spec, || Page {
        kit: Kit::from_palette(PaletteSeed {
            bg: rune::Color::WHITE,
            fg: rune::Color::BLACK,
            accent: rune::Color::BLACK,
        }),
        menu: false,
        above: 0,
    });
    let mut runtime = host.headless_runtime((400.0, 600.0), Env::new(false, 1.0));
    while runtime.frame(FRAME) {}
    runtime
}

fn frames(runtime: &mut Runtime<Page>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

fn shown(runtime: &Runtime<Page>) -> Option<(String, [f32; 4])> {
    runtime
        .help_tooltip()
        .map(|(words, at)| (words.to_owned(), at))
}

/// The middle of the button keyed `key`.
fn middle(runtime: &Runtime<Page>, key: &str) -> [f32; 2] {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| one.key.as_deref() == Some(key));
    let [x, y, width, height] = one.expect("the button").rect;
    [x + width / 2.0, y + height / 2.0]
}

fn rest_on(runtime: &mut Runtime<Page>, key: &str) {
    let [x, y] = middle(runtime, key);
    runtime.pointer_move(x, y);
}

/// How many of the next half second's frames a window draws for it: Rune counts a tooltip's fade
/// apart from the rest.
fn asked_for(runtime: &mut Runtime<Page>) -> usize {
    (0..30)
        .filter(|_| runtime.frame(FRAME) | runtime.core().tooltip_fading())
        .count()
}

#[test]
fn it_opens_over_what_the_pointer_rests_on_after_its_wait() {
    let mut runtime = open();
    rest_on(&mut runtime, "archive");
    frames(&mut runtime, 33);
    assert_eq!(shown(&runtime), None, "before 600 ms");
    frames(&mut runtime, 6);
    let (words, [x, y, width, height]) = shown(&runtime).expect("after 600 ms");
    assert_eq!(words, "Archive");
    let [to, top] = middle(&runtime, "archive");
    assert!((x + width / 2.0 - to).abs() <= 1.0, "centred: {x} {width}");
    let clear = top - 10.0 - (y + height);
    assert!((clear - 4.0).abs() <= 0.6, "4 over it: {clear}");
    // Fades, and then stands without asking for anything.
    runtime.frame(FRAME);
    assert!(runtime.core().tooltip_fading(), "still fading");
    frames(&mut runtime, 30);
    assert_eq!(asked_for(&mut runtime), 0, "open");
    assert!(!runtime.animating());

    // The next one at once.
    rest_on(&mut runtime, "settle");
    runtime.frame(FRAME);
    assert_eq!(shown(&runtime).map(|one| one.0).as_deref(), Some("Settle"));
}

#[test]
fn it_takes_no_press() {
    let mut runtime = open();
    rest_on(&mut runtime, "archive");
    frames(&mut runtime, 60);
    let [x, y, width, height] = shown(&runtime).expect("open").1;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
    assert_eq!(
        runtime.state.above, 1,
        "the press is for what lies under it"
    );
}

#[test]
fn none_opens_during_a_drag_or_under_a_menu() {
    let mut runtime = open();
    let [x, y] = middle(&runtime, "settle");
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    rest_on(&mut runtime, "archive");
    frames(&mut runtime, 60);
    assert_eq!(shown(&runtime), None, "something is held");

    let mut runtime = open();
    runtime.update(|page, _| page.menu = true);
    runtime.frame(FRAME);
    rest_on(&mut runtime, "archive");
    frames(&mut runtime, 60);
    assert_eq!(shown(&runtime), None, "a menu lies over it");
}

#[test]
fn the_keyboard_opens_it_at_once() {
    let mut runtime = open();
    runtime.key(KeyEvent::from(Key::Tab));
    frames(&mut runtime, 2);
    assert_eq!(shown(&runtime).map(|one| one.0).as_deref(), Some("Archive"));
}

#[test]
fn with_reduced_motion_it_does_not_fade() {
    let mut runtime = open();
    runtime.set_system_reduced_motion(true);
    frames(&mut runtime, 2);
    rest_on(&mut runtime, "archive");
    frames(&mut runtime, 39);
    assert!(shown(&runtime).is_some());
    assert!(!runtime.core().tooltip_fading());
    assert_eq!(asked_for(&mut runtime), 0, "nothing fades");
}

#[test]
fn covered_it_asks_for_no_frame() {
    let mut runtime = open();
    assert_eq!(asked_for(&mut runtime), 0, "none open");
    rest_on(&mut runtime, "archive");
    frames(&mut runtime, 60);
    runtime.set_live_visible(false);
    frames(&mut runtime, 2);
    assert_eq!(asked_for(&mut runtime), 0, "covered");
}
