//! What a person sees of each part's movement, on Rune's own clock.

use rune::{App as Host, AppSpec, Color, Cx, El, Env, Runtime, col};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::news::News;
use talia_native_parts::switch::{Size, Switch};
use talia_native_parts::{Paint, checkbox, list};

struct Page {
    kit: Kit,
    on: bool,
    ticked: bool,
    size: Size,
    mixed: bool,
    disabled: bool,
    rows: Vec<&'static str>,
    news: News<()>,
}

fn paint(kit: &Kit) -> Paint<'_> {
    Paint {
        kit,
        ground: Color::WHITE,
        raised: Color::WHITE,
        words: Color::BLACK,
        muted: color("#636363"),
        line: color("#e2e2e2"),
        hover: Color::BLACK.alpha(0.06),
        input: color("#d4d4d8"),
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    page.news.begin();
    let rows = page.rows.clone();
    let count = rows.len();
    let names = rows.clone();
    let list = col()
        .key("list")
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            count,
            50.0,
            move |_: &Page, at| rows[at].into(),
            move |_: &Page, at| list::row(col().h(50.0).label(names[at]).role("listitem")),
        );
    let turn = Switch::new(page.on)
        .size(page.size)
        .mixed(page.mixed)
        .disabled(page.disabled)
        .build(paint(&page.kit))
        .key("switch")
        .label("Tide");
    let turn = if page.disabled {
        turn
    } else {
        turn.on_press(|page: &mut Page| page.on = !page.on)
    };
    let tick = |key: &str, on: bool, mixed: bool| {
        checkbox::Checkbox::new(on)
            .mixed(mixed)
            .label(key)
            .hide_label()
            .disabled(page.disabled)
            .build(paint(&page.kit))
            .key(key.to_owned())
    };
    let window = col()
        .w_full()
        .h_full()
        .child(turn)
        .child(tick("unticked", false, false))
        .child(tick("ticked", page.ticked, false))
        .child(tick("some", false, true))
        .child(checkbox::mark(paint(&page.kit), page.ticked).key("mark-ticked"))
        .child(checkbox::mark(paint(&page.kit), false).key("mark-unticked"))
        .child(
            page.news.moves(
                &(),
                col()
                    .key("scroll")
                    .h(400.0)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rune::el().key("top").h(0.0))
                    .child(list),
            ),
        );
    page.news.window(window)
}

fn window(rows: &[&'static str]) -> Runtime<Page> {
    let rows = rows.to_vec();
    let spec = AppSpec::new("parts", (400.0, 600.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || Page {
        kit: dressed(),
        on: false,
        ticked: true,
        size: Size::Usual,
        mixed: false,
        disabled: false,
        rows,
        news: News::default(),
    });
    let mut runtime = host.headless_runtime((400.0, 600.0), Env::new(false, 1.0));
    while runtime.frame(FRAME) {}
    runtime
}

const FRAME: f64 = 1.0 / 60.0;

/// The kit as the app hands it on.
fn dressed() -> Kit {
    let mut kit = Kit::from_palette(PaletteSeed {
        bg: color("#f5f5f5"),
        fg: Color::BLACK,
        accent: color("#1b4ed8"),
    });
    checkbox::dress(&mut kit, Color::BLACK, Color::WHITE, color("#e2e2e2"));
    kit
}

/// The knob's distance from the left edge of its track.
fn knob(runtime: &Runtime<Page>) -> f32 {
    let all = runtime.elements();
    let track = all
        .iter()
        .position(|one| one.key.as_deref() == Some("switch"));
    let track = track.expect("the switch");
    let knob = all.iter().rfind(|one| one.parent == Some(track));
    knob.expect("the knob").rect[0] - all[track].rect[0]
}

/// Changes the page as a server's news do: nobody pressed, and nothing asks to move.
fn told(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, _| change(page));
}

/// The same, where the news move the list.
fn moved(runtime: &mut Runtime<Page>, rows: &[&'static str]) {
    runtime.update(|page, tx| {
        page.rows = rows.to_vec();
        page.news.ask((), tx, list::curve());
        tx.keep_on_screen("top");
    });
}

/// The row's top, height and how much of it is seen; and whether it is leaving.
fn row(runtime: &Runtime<Page>, name: &str) -> Option<([f32; 3], bool)> {
    let mut all = runtime.elements().into_iter();
    let row = all.find(|one| one.role == "listitem" && one.label.as_deref() == Some(name))?;
    Some(([row.rect[1], row.rect[3], row.opacity], row.exiting))
}

fn top(runtime: &Runtime<Page>, name: &str) -> f32 {
    row(runtime, name).expect("the row").0[0]
}

fn frames(runtime: &mut Runtime<Page>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..60 {
        // What waits for its delayed start sleeps: no frame, and a wake that is set.
        if !runtime.frame(FRAME) && runtime.next_wake().is_none() {
            assert!(!runtime.animating());
            return;
        }
    }
    panic!("it never comes to rest");
}

#[test]
fn the_knob_takes_its_time_without_a_press() {
    let mut runtime = window(&[]);
    let [off, on] = [2.0, 14.0];
    assert_eq!(knob(&runtime), off);
    told(&mut runtime, |page| page.on = true);
    frames(&mut runtime, 1);
    let first = knob(&runtime);
    assert!(first > off && first < 6.0, "{first}");
    frames(&mut runtime, 4);
    let half = knob(&runtime);
    assert!(half > 9.0 && half < on, "{half}");
    frames(&mut runtime, 5);
    assert_eq!(knob(&runtime), on);
    rest(&mut runtime);
}

#[test]
fn with_reduced_motion_the_knob_is_there_at_once() {
    let mut runtime = window(&[]);
    runtime.set_system_reduced_motion(true);
    told(&mut runtime, |page| page.on = true);
    frames(&mut runtime, 1);
    assert_eq!(knob(&runtime), 14.0);
    rest(&mut runtime);
}

/// How many of the frames of a second ask for one more, at once or at a later time.
fn asked(runtime: &mut Runtime<Page>) -> usize {
    let more = |_: &usize| runtime.frame(FRAME) || runtime.next_wake().is_some();
    (0..60).filter(more).count()
}

#[test]
fn a_switch_and_a_box_that_have_turned_ask_for_no_more_frames() {
    let mut runtime = window(&[]);
    told(&mut runtime, |page| {
        page.on = true;
        page.ticked = false;
    });
    rest(&mut runtime);
    assert_eq!(asked(&mut runtime), 0);
}

#[test]
fn a_switch_and_a_box_that_turn_in_a_covered_window_ask_for_no_frame() {
    let mut runtime = window(&[]);
    runtime.set_live_visible(false);
    told(&mut runtime, |page| {
        page.on = true;
        page.ticked = false;
    });
    assert_eq!(asked(&mut runtime), 0);
}

#[test]
fn the_others_close_up_behind_a_row_that_leaves() {
    let mut runtime = window(&["a", "b", "c"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["a", "c"]);
    frames(&mut runtime, 2);
    let (_, leaving) = row(&runtime, "b").expect("it is seen leaving");
    assert!(leaving);
    let at = top(&runtime, "c");
    assert!(at > first + 60.0 && at < first + 95.0, "{at}");
    assert_eq!(top(&runtime, "a"), first);
    frames(&mut runtime, 12);
    assert!(row(&runtime, "b").is_none());
    assert!((top(&runtime, "c") - first - 50.0).abs() < 0.5);
    rest(&mut runtime);
}

#[test]
fn the_others_make_room_for_a_row_that_comes() {
    let mut runtime = window(&["a", "c"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["a", "b", "c"]);
    frames(&mut runtime, 2);
    let at = top(&runtime, "c");
    assert!(at > first + 55.0 && at < first + 90.0, "{at}");
    frames(&mut runtime, 12);
    assert!((top(&runtime, "c") - first - 100.0).abs() < 0.5);
    rest(&mut runtime);
}

#[test]
fn news_that_do_not_ask_to_move_land_at_once() {
    let mut runtime = window(&["a", "b", "c"]);
    let first = top(&runtime, "a");
    told(&mut runtime, |page| page.rows = vec!["a", "c"]);
    frames(&mut runtime, 1);
    assert_eq!(top(&runtime, "c"), first + 50.0);
    assert!(row(&runtime, "b").is_none());
}

fn color(name: &str) -> Color {
    rune::hex(name).expect("a colour")
}

/// An element's size, corner, how much of it is seen, and what it is filled with.
fn found(runtime: &Runtime<Page>, key: &str) -> rune::ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

/// The switch's knob, the last element in its track.
fn knob_of(runtime: &Runtime<Page>) -> rune::ElementInfo {
    let all = runtime.elements();
    let track = all
        .iter()
        .position(|one| one.key.as_deref() == Some("switch"));
    let track = track.expect("the switch");
    let knob = all.into_iter().rfind(|one| one.parent == Some(track));
    knob.expect("the knob")
}

fn size(one: &rune::ElementInfo) -> [f32; 2] {
    [one.rect[2], one.rect[3]]
}

#[test]
fn a_switch_has_three_sizes() {
    let mut runtime = window(&[]);
    for (form, track, side, way) in [
        (Size::Usual, [30.0, 18.0], 14.0, 14.0),
        (Size::Small, [26.0, 16.0], 12.0, 12.0),
        (Size::Tiny, [22.0, 14.0], 10.0, 10.0),
    ] {
        told(&mut runtime, |page| {
            page.size = form;
            page.on = false;
        });
        rest(&mut runtime);
        assert_eq!(size(&found(&runtime, "switch")), track, "{form:?}");
        assert_eq!(size(&knob_of(&runtime)), [side, side], "{form:?}");
        assert_eq!(knob(&runtime), 2.0);
        told(&mut runtime, |page| page.on = true);
        rest(&mut runtime);
        assert_eq!(knob(&runtime), way, "{form:?}");
    }
}

#[test]
fn a_mixed_switch_has_its_knob_in_the_middle() {
    let mut runtime = window(&[]);
    let off = found(&runtime, "switch").fill;
    told(&mut runtime, |page| {
        page.on = true;
        page.mixed = true;
    });
    rest(&mut runtime);
    assert_eq!(knob(&runtime), 8.0);
    assert!((knob_of(&runtime).opacity - 0.7).abs() < 0.01);
    assert_eq!(found(&runtime, "switch").fill, off);
}

#[test]
fn a_switch_is_turned_by_the_pointer_and_the_keys_unless_it_is_disabled() {
    let mut runtime = window(&[]);
    runtime.click("switch");
    rest(&mut runtime);
    assert!(runtime.state.on);
    assert!(found(&runtime, "switch").focusable);
    // In a window of its own: after the click the switch has the focus already, and Tab leaves it.
    let mut runtime = window(&[]);
    runtime.key(rune::KeyEvent::from(rune::Key::Tab));
    rest(&mut runtime);
    assert!(found(&runtime, "switch").focus_visible);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    rest(&mut runtime);
    assert!(runtime.state.on, "Enter turns it");
    told(&mut runtime, |page| page.disabled = true);
    rest(&mut runtime);
    let turn = found(&runtime, "switch");
    assert!(turn.disabled && !turn.focusable);
    assert!((turn.opacity - 0.64).abs() < 0.01, "{}", turn.opacity);
}

/// The box of the checkbox with that key, and the mark in it.
fn boxed(runtime: &Runtime<Page>, name: &str) -> (rune::ElementInfo, rune::ElementInfo) {
    let all = runtime.elements();
    let row = all.iter().position(|one| one.key.as_deref() == Some(name));
    let row = row.unwrap_or_else(|| panic!("{name}"));
    let square = all
        .iter()
        .position(|one| one.parent == Some(row) && one.key.as_deref() == Some("control"))
        .expect("its box");
    let mark = all
        .iter()
        .find(|one| one.parent == Some(square))
        .expect("its mark");
    (all[square].clone(), mark.clone())
}

#[test]
fn a_checkbox_fills_when_ticked_and_has_a_dash_inside_its_edge_when_mixed() {
    let runtime = window(&[]);
    for name in ["unticked", "ticked", "some"] {
        let (square, mark) = boxed(&runtime, name);
        assert_eq!(size(&square), [16.0, 16.0], "{name}");
        assert_eq!(square.radius, 4.0, "{name}");
        assert_eq!(size(&mark), [12.0, 12.0], "{name}");
    }
    assert_eq!(boxed(&runtime, "ticked").0.fill, Color::BLACK);
    assert_eq!(boxed(&runtime, "unticked").0.fill, Color::WHITE);
    assert_eq!(boxed(&runtime, "some").0.fill, Color::WHITE);
    assert_eq!(boxed(&runtime, "unticked").1.opacity, 0.0);
    assert_eq!(boxed(&runtime, "some").1.opacity, 1.0);
    for (name, fill) in [
        ("mark-ticked", Color::BLACK),
        ("mark-unticked", Color::WHITE),
    ] {
        let mark = found(&runtime, name);
        assert_eq!(size(&mark), [16.0, 16.0], "{name}");
        assert_eq!((mark.radius, mark.fill), (4.0, fill), "{name}");
    }
}

#[test]
fn a_disabled_checkbox_keeps_its_fill_and_is_dimmed() {
    let mut runtime = window(&[]);
    told(&mut runtime, |page| page.disabled = true);
    rest(&mut runtime);
    let (square, mark) = boxed(&runtime, "ticked");
    assert_eq!(square.fill, Color::BLACK);
    assert!((square.opacity - 0.64).abs() < 0.01, "{}", square.opacity);
    assert!(mark.opacity > 0.0);
}

#[test]
fn in_dark_a_mixed_switch_has_the_knob_of_one_that_is_off() {
    let mut runtime = window(&[]);
    told(&mut runtime, |page| page.kit = Kit::neutral(true));
    rest(&mut runtime);
    let off = knob_of(&runtime).fill;
    assert_eq!(found(&runtime, "switch").fill, color("#d4d4d8"));
    told(&mut runtime, |page| page.mixed = true);
    rest(&mut runtime);
    assert_eq!(knob_of(&runtime).fill, off);
    assert_ne!(off, Color::WHITE);
}
