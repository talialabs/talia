//! What a person sees of the surface that changes its size, on Rune's own clock.
//!
//! The window is 400 by 600; the surface stands on the line 300 from the top, in the middle.

use rune::{App as Host, AppSpec, Color, Cx, Easing, El, ElementInfo, Env, Runtime, col, el};
use talia_native_parts::news::News;
use talia_native_parts::surface::Surface;
use talia_native_parts::values;

struct Page {
    surface: Surface,
    content: Option<(&'static str, [f32; 2])>,
    whose: &'static str,
    /// A part of it that opens, which is there with any content.
    opened: bool,
    /// The line it stands on, from the left.
    line: f32,
    /// How many layouts later the line has its width, as that of a pane in a window.
    late: usize,
    /// Until then it is 80 wide.
    narrow_first: bool,
    corner: f32,
    above: f32,
    news: News<&'static str>,
    approved: u32,
    under: u32,
}

const FRAME: f64 = 1.0 / 60.0;

fn view(page: &Page, cx: &mut Cx<Page>) -> El {
    page.surface.belongs_to(page.whose);
    let opened = page.opened && page.content.is_some();
    let opened = (page.surface).opens(opened.then(|| el().key("opened").size(20.0, 20.0)));
    let content = page.content.map(|(name, [width, height])| {
        let approve = el()
            .key("approve")
            .size(60.0, 20.0)
            .role("button")
            .label("Approve")
            .on_press(|page: &mut Page| page.approved += 1);
        let content = col().w(width).h(height).items_center();
        (name, content.child(approve).children(opened))
    });
    let surface = page.surface.draw(
        cx,
        "surface",
        col().fill(Color::WHITE),
        page.corner,
        content,
    );
    let surface = page.news.moves(&"pill", surface);
    let under = el()
        .key("under")
        .w_full()
        .h(40.0)
        .role("button")
        .label("Under")
        .on_press(|page: &mut Page| page.under += 1);
    let mut line = page.line;
    let after = (0..page.late).map(|at| {
        let key = format!("after-{at}");
        let one = el().key(key.clone()).w(line).h(0.0);
        let first = if page.narrow_first { 80.0 } else { line };
        line = cx.layout_size(&key).map_or(first, |[width, _]| width);
        one
    });
    let after: Vec<El> = after.collect();
    let window = col()
        .children(after)
        .w_full()
        .h_full()
        .child(col().h(page.above).justify_end().child(under))
        .child(col().w(line).child(surface))
        .child(col().key("below").h(100.0));
    page.news.window(window)
}

fn empty() -> Runtime<Page> {
    let spec = AppSpec::new("parts", (400.0, 600.0), || unreachable!(), view);
    let host = Host::new_with(spec, || Page {
        surface: Surface::default(),
        content: None,
        whose: "",
        opened: false,
        line: 400.0,
        late: 0,
        narrow_first: false,
        corner: 16.0,
        above: 300.0,
        news: News::default(),
        approved: 0,
        under: 0,
    });
    let mut runtime = host.headless_runtime((400.0, 600.0), Env::new(false, 1.0));
    while runtime.frame(FRAME) {}
    runtime
}

/// With content of this size, come and at rest.
fn open(size: [f32; 2]) -> Runtime<Page> {
    let mut runtime = empty();
    pressed(&mut runtime, |page| page.content = Some(("a", size)));
    rest(&mut runtime);
    runtime
}

/// Changes the page as a server's news do: nobody pressed, and nothing asks to move.
fn told(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, _| {
        page.news.over();
        change(page);
        page.news.begin();
    });
}

/// The same, where the news also move `place`: the app's list, or the surface.
fn asked(runtime: &mut Runtime<Page>, place: &'static str, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, tx| {
        page.news.over();
        change(page);
        page.news.ask(place, tx, values::out(values::SHIFT));
        page.news.begin();
    });
}

/// The same as what a press does.
fn pressed(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, tx| {
        page.news.over();
        change(page);
        page.news.begin();
        tx.animated();
    });
}

fn frames(runtime: &mut Runtime<Page>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..90 {
        if !runtime.frame(FRAME) {
            assert!(!runtime.animating());
            return;
        }
    }
    panic!("it never comes to rest");
}

fn find(runtime: &Runtime<Page>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
}

fn surface(runtime: &Runtime<Page>) -> ElementInfo {
    find(runtime, "surface").expect("the surface")
}

fn size(runtime: &Runtime<Page>) -> [f32; 2] {
    let one = surface(runtime);
    [one.rect[2], one.rect[3]]
}

/// The middle of the bottom edge.
fn foot(runtime: &Runtime<Page>) -> [f32; 2] {
    let [x, y, width, height] = surface(runtime).rect;
    [x + width / 2.0, y + height]
}

fn close(one: f32, other: f32, by: f32) -> bool {
    (one - other).abs() <= by
}

/// How far along the pill's curve a movement of `time` seconds is after `count` frames.
fn along(count: u8, time: f32) -> f32 {
    Easing::ENTER.eval((f32::from(count) / 60.0 / time).min(1.0))
}

fn still(runtime: &Runtime<Page>) -> Option<f64> {
    runtime.state.surface.still_since(runtime.clock())
}

fn press(runtime: &mut Runtime<Page>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

#[test]
fn the_size_glides_in_its_own_times_from_the_foot() {
    // Nobody pressed; the news ask for the surface; the news ask for something else.
    for place in [None, Some("pill"), Some("list")] {
        let mut runtime = open([200.0, 100.0]);
        let change = |page: &mut Page| page.content = Some(("a", [360.0, 160.0]));
        match place {
            Some(place) => asked(&mut runtime, place, change),
            None => told(&mut runtime, change),
        }
        assert_eq!(size(&runtime), [200.0, 100.0], "at the start");
        for count in 1..=18 {
            runtime.frame(FRAME);
            let [width, height] = size(&runtime);
            assert!(
                close(width, 200.0 + 160.0 * along(count, 0.26), 0.7),
                "frame {count}: width {width}"
            );
            assert!(
                close(height, 100.0 + 60.0 * along(count, 0.24), 0.7),
                "frame {count}: height {height}"
            );
            let [x, y] = foot(&runtime);
            assert!(close(x, 200.0, 0.6) && close(y, 300.0, 0.6), "{x} {y}");
            assert_eq!(find(&runtime, "below").expect("below").rect[1], 300.0);
        }
        assert_eq!(size(&runtime), [360.0, 160.0], "at the end");
        rest(&mut runtime);
    }
}

#[test]
fn a_change_half_way_goes_on_from_where_it_is() {
    let mut runtime = open([200.0, 100.0]);
    told(&mut runtime, |page| {
        page.content = Some(("a", [360.0, 200.0]))
    });
    frames(&mut runtime, 4);
    let mut last = size(&runtime);
    assert!(last[0] > 210.0 && last[0] < 350.0, "half way: {last:?}");
    told(&mut runtime, |page| {
        page.content = Some(("a", [100.0, 40.0]))
    });
    for count in 0..40 {
        runtime.frame(FRAME);
        let now = size(&runtime);
        // No jump to where it was going, nor back to where it came from.
        assert!(
            close(now[0], last[0], 60.0) && close(now[1], last[1], 50.0),
            "frame {count}: {last:?} then {now:?}"
        );
        let [x, y] = foot(&runtime);
        assert!(close(x, 200.0, 0.6) && close(y, 300.0, 0.6), "{x} {y}");
        last = now;
    }
    assert_eq!(last, [100.0, 40.0]);
}

#[test]
fn it_comes_and_goes_small_from_below() {
    let mut runtime = empty();
    pressed(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 100.0]))
    });
    frames(&mut runtime, 2);
    let start = surface(&runtime);
    assert!(start.opacity < 0.5 && start.scale < 0.98, "{start:?}");
    // What is in it comes with it, not by a fade of its own as well: else the box is empty first.
    let within = find(&runtime, "surface-face-a").expect("the content");
    assert!(
        close(within.opacity, start.opacity, 0.01),
        "{} in {}",
        within.opacity,
        start.opacity
    );
    assert!(foot(&runtime)[1] > 300.5 && foot(&runtime)[1] <= 303.0);
    frames(&mut runtime, 3);
    let middle = surface(&runtime);
    assert!(middle.opacity > start.opacity && middle.opacity < 0.99);
    assert!(middle.scale > start.scale && middle.scale < 1.0);
    rest(&mut runtime);
    let end = surface(&runtime);
    assert_eq!((end.opacity, end.scale), (1.0, 1.0));
    assert_eq!(end.rect, [100.0, 200.0, 200.0, 100.0]);

    let approve = find(&runtime, "approve").expect("the button").rect;
    press(&mut runtime, approve[0] + 30.0, approve[1] + 10.0);
    assert_eq!(runtime.state.approved, 1, "at rest it takes one");
    rest(&mut runtime);

    pressed(&mut runtime, |page| page.content = None);
    frames(&mut runtime, 3);
    let going = surface(&runtime);
    assert!(going.exiting && going.opacity < 0.9 && going.scale < 0.99);
    // It stays where it was, but for the way it goes: its own size, 3 points lower.
    let [x, y] = foot(&runtime);
    assert!(close(x, 200.0, 0.6) && y > 300.0 && y <= 303.0, "{x} {y}");
    assert!(close(going.rect[2] / going.scale, 200.0, 0.6), "{going:?}");
    // What leaves takes no press.
    let approve = find(&runtime, "approve").expect("it is still drawn").rect;
    press(
        &mut runtime,
        approve[0] + approve[2] / 2.0,
        approve[1] + approve[3] / 2.0,
    );
    assert_eq!(runtime.state.approved, 1, "and not while it goes");
    frames(&mut runtime, 7);
    assert!(find(&runtime, "surface").is_none(), "gone after 140 ms");
    rest(&mut runtime);
}

/// What opens in it comes with it, and not after an empty box.
#[test]
fn what_opens_in_a_new_surface_is_seen_as_soon_as_that() {
    let mut runtime = empty();
    told(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 100.0]));
        page.opened = true;
    });
    runtime.frame(FRAME);
    let opened = find(&runtime, "opened").expect("what opens");
    assert_eq!((opened.opacity, surface(&runtime).opacity), (1.0, 1.0));
    rest(&mut runtime);

    // In one that is there already it fades in.
    told(&mut runtime, |page| page.opened = false);
    rest(&mut runtime);
    told(&mut runtime, |page| page.opened = true);
    runtime.frame(FRAME);
    let opened = find(&runtime, "opened").expect("what opens");
    assert!(opened.opacity < 0.05, "{}", opened.opacity);
}

/// The pane of the pill shows another thread: its content stands there in its own size, and the
/// next change of it moves again.
#[test]
fn what_belongs_to_another_stands_at_once() {
    for (name, was_open) in [("b", false), ("b", true), ("a", false)] {
        let mut runtime = open([200.0, 100.0]);
        told(&mut runtime, |page| page.opened = was_open);
        rest(&mut runtime);
        told(&mut runtime, |page| {
            page.whose = "another";
            page.content = Some((name, [360.0, 160.0]));
            page.opened = true;
        });
        runtime.frame(FRAME);
        assert_eq!(size(&runtime), [360.0, 160.0], "{name}");
        assert_eq!(still(&runtime), None, "{name}: no press of a pointer yet");
        let face = find(&runtime, &format!("surface-face-{name}")).expect("the content");
        let opened = find(&runtime, "opened").expect("what opens");
        assert_eq!((face.opacity, opened.opacity), (1.0, 1.0), "{name}");
        rest(&mut runtime);

        told(&mut runtime, |page| {
            page.content = Some((name, [200.0, 100.0]))
        });
        runtime.frame(FRAME);
        let [width, _] = size(&runtime);
        assert!(width > 201.0 && width < 359.9, "{name}: {width}");
    }
}

#[test]
fn what_is_new_in_it_fades_in_from_below() {
    let mut runtime = open([200.0, 100.0]);
    told(&mut runtime, |page| {
        page.content = Some(("b", [200.0, 100.0]))
    });
    runtime.frame(FRAME);
    let start = find(&runtime, "surface-face-b").expect("the new content");
    assert!(start.opacity < 0.05, "{}", start.opacity);
    assert!(close(start.rect[1], 202.0, 0.2), "{}", start.rect[1]);
    frames(&mut runtime, 5);
    let middle = find(&runtime, "surface-face-b").expect("the new content");
    assert!(middle.opacity > 0.3 && middle.opacity < 0.9);
    assert!(middle.rect[1] > 200.1 && middle.rect[1] < 201.9);
    frames(&mut runtime, 6);
    let end = find(&runtime, "surface-face-b").expect("the new content");
    assert_eq!((end.opacity, end.rect[1]), (1.0, 200.0), "after 180 ms");
    rest(&mut runtime);

    // The same after a press: the old content does not stay over the new while it fades.
    pressed(&mut runtime, |page| {
        page.content = Some(("c", [200.0, 100.0]))
    });
    runtime.frame(FRAME);
    assert!(find(&runtime, "surface-face-b").is_none(), "gone at once");
    let start = find(&runtime, "surface-face-c").expect("the new content");
    assert!(start.opacity < 0.05, "{}", start.opacity);
    // What is in it fades with it, not by a fade of its own as well.
    frames(&mut runtime, 4);
    let face = find(&runtime, "surface-face-c").expect("the new content");
    let within = find(&runtime, "approve").expect("in it");
    assert!(
        close(face.opacity, within.opacity, 0.01),
        "{} {}",
        face.opacity,
        within.opacity
    );
    rest(&mut runtime);
}

#[test]
fn it_is_never_wider_than_the_line_it_stands_on() {
    let runtime = open([700.0, 100.0]);
    let one = surface(&runtime);
    assert_eq!([one.rect[0], one.rect[2]], [0.0, 400.0]);
}

/// A pane that gets its room, or a window that is dragged: the box does not follow after it.
#[test]
fn it_has_its_size_at_once_in_another_room() {
    let wide = |runtime: &Runtime<Page>| size(runtime)[0];
    for by_hand in [false, true] {
        let mut runtime = open([700.0, 100.0]);
        for line in [300.0, 120.0, 380.0] {
            let change = move |page: &mut Page| page.line = line;
            match by_hand {
                true => pressed(&mut runtime, change),
                false => told(&mut runtime, change),
            }
            runtime.frame(FRAME);
            assert_eq!(wide(&runtime), line, "in the first frame");
            runtime.frame(FRAME);
            assert_eq!(wide(&runtime), line, "and in the next");
        }
        rest(&mut runtime);
        // What is in it still moves it.
        told(&mut runtime, |page| {
            page.content = Some(("a", [200.0, 100.0]))
        });
        frames(&mut runtime, 3);
        let width = wide(&runtime);
        assert!(width > 201.0 && width < 379.0, "{width}");
    }
}

/// The line may have its width some layouts later, and the content's size one more: that comes in the
/// next frame then. No frame has the box on its way between the two.
#[test]
fn it_does_not_follow_a_room_that_comes_late() {
    for late in 1..=12 {
        let mut runtime = open([700.0, 100.0]);
        runtime.state.late = late;
        rest(&mut runtime);
        told(&mut runtime, |page| page.line = 120.0);
        for _ in 0..20 {
            told(&mut runtime, |_| ());
            runtime.frame(FRAME);
            let width = size(&runtime)[0];
            assert!(width == 400.0 || width == 120.0, "{late}: {width}");
        }
        assert_eq!(size(&runtime)[0], 120.0, "{late}");
    }
}

/// The window's first frames: the pane is narrow until it is known how wide the window is.
#[test]
fn it_does_not_grow_out_of_the_first_narrow_room() {
    for late in 1..=12 {
        let mut runtime = empty();
        told(&mut runtime, |page| {
            page.narrow_first = true;
            page.late = late;
            page.content = Some(("a", [300.0, 100.0]));
        });
        let mut widths = Vec::new();
        for _ in 0..20 {
            // With one layout it sees to that itself; what comes later is the window's to draw.
            if late > 1 {
                told(&mut runtime, |_| ());
            }
            runtime.frame(FRAME);
            widths.push(size(&runtime)[0]);
        }
        let between = |width: &f32| *width != 80.0 && *width != 300.0;
        assert!(!widths.iter().any(between), "{late}: {widths:?}");
        assert_eq!(widths.last(), Some(&300.0), "{late}: {widths:?}");
    }
}

#[test]
fn the_corner_turns_with_a_press_and_at_once_on_news() {
    let mut runtime = open([200.0, 100.0]);
    pressed(&mut runtime, |page| page.corner = 24.0);
    frames(&mut runtime, 4);
    let middle = surface(&runtime).radius;
    assert!(middle > 16.5 && middle < 23.5, "{middle}");
    rest(&mut runtime);
    assert_eq!(surface(&runtime).radius, 24.0);
    told(&mut runtime, |page| page.corner = 18.0);
    runtime.frame(FRAME);
    assert_eq!(surface(&runtime).radius, 18.0);
}

#[test]
fn with_reduced_motion_everything_lands() {
    let mut runtime = empty();
    runtime.set_system_reduced_motion(true);
    pressed(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 100.0]))
    });
    frames(&mut runtime, 2);
    let come = surface(&runtime);
    assert_eq!((come.opacity, come.scale), (1.0, 1.0));
    assert_eq!(come.rect, [100.0, 200.0, 200.0, 100.0]);
    rest(&mut runtime);
    pressed(&mut runtime, |page| {
        page.content = Some(("b", [300.0, 60.0]));
        page.corner = 24.0;
    });
    frames(&mut runtime, 2);
    assert_eq!(surface(&runtime).rect, [50.0, 240.0, 300.0, 60.0]);
    assert_eq!(surface(&runtime).radius, 24.0);
    assert_eq!(find(&runtime, "surface-face-b").expect("new").opacity, 1.0);
    rest(&mut runtime);
    pressed(&mut runtime, |page| page.content = None);
    runtime.frame(FRAME);
    assert!(find(&runtime, "surface").is_none());
}

/// How many of the next half second's frames it asks for.
fn asked_for(runtime: &mut Runtime<Page>) -> usize {
    (0..30).filter(|_| runtime.frame(FRAME)).count()
}

#[test]
fn at_rest_it_asks_for_no_frame() {
    let mut runtime = empty();
    assert_eq!(asked_for(&mut runtime), 0, "away");
    pressed(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 100.0]))
    });
    rest(&mut runtime);
    assert_eq!(asked_for(&mut runtime), 0, "open");
    // The same content again is no change.
    told(&mut runtime, |_| {});
    runtime.frame(FRAME);
    assert_eq!(asked_for(&mut runtime), 0, "drawn again");
    assert!(!runtime.animating());

    runtime.set_live_visible(false);
    assert_eq!(asked_for(&mut runtime), 0, "covered");
    told(&mut runtime, |page| {
        page.content = Some(("b", [300.0, 60.0]))
    });
    rest(&mut runtime);
    assert_eq!(asked_for(&mut runtime), 0, "covered, after a change");
}

#[test]
fn it_says_since_when_it_has_stood_still() {
    let mut runtime = empty();
    assert_eq!(still(&runtime), None, "not there");
    pressed(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 100.0]))
    });
    let came = runtime.clock();
    runtime.frame(FRAME);
    assert_eq!(still(&runtime), None, "just come");
    rest(&mut runtime);
    frames(&mut runtime, 30);
    let first = still(&runtime).expect("still");
    assert!(first >= came + 0.26 && first < came + 0.4, "{first} {came}");

    // Another size, the same content.
    let changed = runtime.clock();
    told(&mut runtime, |page| {
        page.content = Some(("a", [300.0, 160.0]))
    });
    frames(&mut runtime, 4);
    assert_eq!(still(&runtime), None, "while it grows");
    frames(&mut runtime, 30);
    let second = still(&runtime).expect("still");
    assert!(second >= changed + 0.26, "{second} {changed}");

    // Other content of the same size.
    let changed = runtime.clock();
    told(&mut runtime, |page| {
        page.content = Some(("b", [300.0, 160.0]))
    });
    runtime.frame(FRAME);
    assert_eq!(still(&runtime), None, "new content");
    frames(&mut runtime, 30);
    assert!(still(&runtime).expect("still") >= changed + 0.18);

    // Its place moves: something above it grows.
    let changed = runtime.clock();
    told(&mut runtime, |page| page.above = 340.0);
    frames(&mut runtime, 30);
    assert!(still(&runtime).expect("still") >= changed, "it was moved");

    told(&mut runtime, |page| page.content = None);
    runtime.frame(FRAME);
    assert_eq!(still(&runtime), None, "gone");
}

/// A press between the frame that shows the content at its new place and the box's first step.
#[test]
fn content_that_has_just_grown_is_not_still_for_a_press() {
    let mut runtime = open([200.0, 100.0]);
    frames(&mut runtime, 30);
    told(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 200.0]))
    });
    runtime.frame(FRAME);
    runtime.pointer_move(200.0, 110.0);
    runtime.pointer_down(200.0, 110.0);
    assert_eq!(still(&runtime), None);
}

#[test]
fn what_is_not_yet_shown_takes_no_press() {
    let mut runtime = open([200.0, 100.0]);
    told(&mut runtime, |page| {
        page.content = Some(("a", [200.0, 200.0]))
    });
    runtime.frame(FRAME);
    // The button lies at the top of the new content; the box has not reached it.
    let approve = find(&runtime, "approve").expect("approve").rect;
    assert!(approve[1] < surface(&runtime).rect[1]);
    press(&mut runtime, 200.0, approve[1] + 4.0);
    assert_eq!(runtime.state.approved, 0);
    rest(&mut runtime);
    press(&mut runtime, 200.0, approve[1] + 4.0);
    assert_eq!(runtime.state.approved, 1, "and once it has, it does");
}

#[test]
fn beside_it_the_window_takes_presses() {
    let mut runtime = open([200.0, 100.0]);
    press(&mut runtime, 20.0, 280.0);
    press(&mut runtime, 380.0, 280.0);
    assert_eq!(runtime.state.under, 2);
    press(&mut runtime, 200.0, 280.0);
    assert_eq!(runtime.state.under, 2, "not through the box");
}
