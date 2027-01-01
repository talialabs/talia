//! What a person sees of each part's movement, on Rune's own clock.

use rune::{
    Align, App as Host, AppSpec, Color, Cx, Easing, El, Env, Key, KeyEvent, PaintCommand, Runtime,
    Side, col,
};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::list::{self, Line, Moves, Rows};
use talia_native_parts::news::News;
use talia_native_parts::switch::{Size, Switch};
use talia_native_parts::{Paint, checkbox, popover};

struct Page {
    kit: Kit,
    on: bool,
    ticked: bool,
    size: Size,
    mixed: bool,
    disabled: bool,
    /// What is said above the switch, line by line.
    said: Vec<&'static str>,
    rows: Vec<&'static str>,
    /// What stands at the foot of a short list.
    foot: Vec<&'static str>,
    /// The height by which a row counts as gone far.
    reach: f32,
    list: Rows,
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
        red: color("#fb2c36"),
        styled: false,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    page.news.begin();
    // A line that comes in does something, so Rune draws a second time before it shows the first.
    let said = { page.said.iter() }.map(|line| {
        let line = rune::text(*line).key(*line);
        line.on_mount(|_: &mut Page, _: &mut rune::Tx| {})
    });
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
    let lines = { page.rows.iter() }.map(|name| Line::new(*name, 50.0).reach(page.reach));
    let foot = { page.foot.iter() }.map(|name| Line::new(*name, 50.0).block(1));
    let how = if page.news.asked(&()) {
        Moves::Near
    } else {
        Moves::Lands
    };
    let moves = page.list.place(lines.chain(foot), how);
    let list = |key: &'static str, first: usize, names: &[&'static str]| {
        let names = names.to_vec();
        let (keyed, drawn) = (page.list.from(first), page.list.from(first));
        col()
            .key(key)
            .growth(list::growth())
            .scroll_anchor_off_top()
            .virtual_rows(
                names.len(),
                50.0,
                move |_: &Page, at| keyed.key(at).into(),
                move |_: &Page, at| {
                    drawn.row(
                        at,
                        col()
                            .h(50.0)
                            .fill(color("#e2e2e2"))
                            .label(names[at])
                            .role("listitem"),
                    )
                },
            )
    };
    let foot = (!page.foot.is_empty()).then(|| {
        let foot = list("foot", page.rows.len(), &page.foot);
        [page.list.room().key("room"), foot]
    });
    let list = list("list", 0, &page.rows);
    let scroll = col().key("scroll");
    let scroll = if moves {
        page.news.moves(&(), scroll)
    } else {
        scroll.instant_changes()
    };
    let window = col()
        .w_full()
        .h_full()
        .child(col().key("said").children(said))
        .child(turn)
        .child(tick("unticked", false, false))
        .child(tick("ticked", page.ticked, false))
        .child(tick("some", false, true))
        .child(checkbox::mark(paint(&page.kit), page.ticked).key("mark-ticked"))
        .child(checkbox::mark(paint(&page.kit), false).key("mark-unticked"))
        .child(
            page.list.viewport(
                scroll
                    .h(400.0)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rune::el().key("top").h(0.0))
                    .child(list)
                    .children(foot.into_iter().flatten()),
                [0.0; 2],
            ),
        );
    page.news.window(window)
}

fn window(rows: &[&'static str]) -> Runtime<Page> {
    let rows = rows.to_vec();
    let spec = AppSpec {
        poll: Some(|page: &mut Page, _, _| {
            page.news.over();
            false
        }),
        ..AppSpec::new("parts", (400.0, 600.0), || unreachable!(), view)
    };
    let host = Host::new_with(spec, move || Page {
        kit: dressed(),
        on: false,
        ticked: true,
        size: Size::Usual,
        mixed: false,
        disabled: false,
        said: Vec::new(),
        rows,
        foot: Vec::new(),
        reach: 0.0,
        list: Rows::default(),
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

/// Rune sleeps while a row waits for its turn to be seen, and wakes for it.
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

/// Turned on with a press whose answer takes several steps, as "Talia Connect" is: it is dimmed
/// at once, the words beside it change, and rows come in below.
#[test]
fn the_knob_arrives_where_its_switch_changes_again_before_it_has_moved() {
    let steps: [(bool, &[&'static str]); 4] = [
        (true, &["Asking"]),
        (true, &["Asking", "Linking"]),
        (false, &["Linked"]),
        (false, &["Linked", "Preview tunnel", "Hold webhooks"]),
    ];
    for between in [0, 1, 3, 20] {
        let mut runtime = window(&[]);
        for on in [true, false, true] {
            for (disabled, said) in steps {
                told(&mut runtime, |page| {
                    (page.on, page.disabled) = (on, disabled);
                    page.said = said.to_vec();
                });
                frames(&mut runtime, between);
            }
            rest(&mut runtime);
            let place = if on { 14.0 } else { 2.0 };
            assert_eq!(knob(&runtime), place, "{on}, {between} frames between");
        }
    }
}

/// The same drawing twice in one frame does not take its time from it either; and where the line
/// that comes in pushes the switch down, the knob stays on its track.
#[test]
fn the_knob_takes_its_time_where_rune_draws_twice() {
    let mut runtime = window(&[]);
    told(&mut runtime, |page| {
        page.on = true;
        page.said = vec!["On"];
    });
    frames(&mut runtime, 1);
    let first = knob(&runtime);
    assert!(first > 2.0 && first < 6.0, "{first}");
    for _ in 0..9 {
        let (track, knob) = (found(&runtime, "switch"), knob_of(&runtime));
        assert!((knob.rect[1] - track.rect[1] - 2.0).abs() < 0.01);
        frames(&mut runtime, 1);
    }
    assert_eq!(knob(&runtime), 14.0);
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
fn a_switch_and_a_box_that_turn_in_a_covered_window_soon_ask_for_no_frame() {
    let mut runtime = window(&[]);
    runtime.set_live_visible(false);
    told(&mut runtime, |page| {
        page.on = true;
        page.ticked = false;
    });
    // As long as the knob's way takes. The app draws no frame of a covered window, so there it
    // waits until the window is seen.
    assert!(asked(&mut runtime) < 10);
    assert_eq!(asked(&mut runtime), 0);
}

/// How much of a row is seen that leaves, or one that comes, in the picture where the others have
/// so much of their way to go. Rune has every fade one picture ahead.
fn seen_leaving(frame: usize) -> f32 {
    // Gone at 40 % of the way, not of the time.
    (0.4 - (1.0 - left(frame + 1))).max(0.0) / 0.4
}

fn seen_coming(frame: usize) -> f32 {
    ((1.0 - left(frame + 1)) - 0.6).max(0.0) / 0.4
}

/// How much of 150 ms of the browser's `ease-out` is still to go after so many frames.
fn left(frames: usize) -> f32 {
    let after = frames as f32 / 60.0 / 0.15;
    1.0 - Easing::cubic(0.0, 0.0, 0.58, 1.0).eval(after.min(1.0))
}

#[track_caller]
fn near(is: f32, should: f32) {
    assert!((is - should).abs() < 0.3, "{is} instead of {should}");
}

#[test]
fn the_others_close_up_behind_a_row_that_leaves() {
    let mut runtime = window(&["a", "b", "c", "d"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["a", "c", "d"]);
    // The first picture is the one that stood; from there it is the web app's own way.
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "a"), first);
        near(top(&runtime, "c"), first + 50.0 + 50.0 * left(frame));
        near(top(&runtime, "d"), first + 100.0 + 50.0 * left(frame));
        let seen = seen_leaving(frame);
        let is = row(&runtime, "b").map_or(0.0, |(at, leaving)| {
            assert!(leaving);
            near(at[0], first + 50.0);
            at[2]
        });
        assert!((is - seen).abs() < 0.06, "{frame}: {is} instead of {seen}");
    }
    assert!(row(&runtime, "b").is_none());
    rest(&mut runtime);
}

#[test]
fn the_others_make_room_for_a_row_that_comes() {
    let mut runtime = window(&["a", "c"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["a", "b", "c"]);
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "c"), first + 100.0 - 50.0 * left(frame));
        let seen = seen_coming(frame);
        let (at, _) = row(&runtime, "b").expect("the row");
        assert!((at[2] - seen).abs() < 0.06, "{frame}: {at:?}, not {seen}");
    }
    rest(&mut runtime);
}

#[test]
fn a_first_row_drops_in() {
    let mut runtime = window(&["b", "c"]);
    let first = top(&runtime, "b");
    moved(&mut runtime, &["a", "b", "c"]);
    // Seen from 60 % of the way, with 40 % of its 40 points to go.
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "b"), first + 50.0 - 50.0 * left(frame));
        let (at, _) = row(&runtime, "a").expect("the row");
        if at[2] > 0.0 {
            assert!(
                (at[0] - (first - 40.0 * left(frame + 1))).abs() < 1.0,
                "{at:?}"
            );
        }
    }
    near(top(&runtime, "a"), first);
    rest(&mut runtime);
}

/// The row that leaves, where another of its name comes.
fn leaves(runtime: &Runtime<Page>, name: &str) -> Option<[f32; 3]> {
    let mut all = runtime.elements().into_iter();
    let row = all.find(|one| one.exiting && one.label.as_deref() == Some(name))?;
    Some([row.rect[1], row.rect[3], row.opacity])
}

#[test]
fn a_first_row_that_leaves_fades_where_it_stood() {
    let mut runtime = window(&["a", "b", "c"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["b", "c"]);
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "b"), first + 50.0 * left(frame));
        if let Some([at, _, seen]) = leaves(&runtime, "a") {
            near(at, first);
            near(seen, seen_leaving(frame));
        }
    }
    assert!(leaves(&runtime, "a").is_none());
    rest(&mut runtime);
}

#[test]
fn what_stands_at_the_foot_of_a_short_list_does_not_move() {
    let mut runtime = window(&["a", "b", "c"]);
    let first = top(&runtime, "a");
    told(&mut runtime, |page| page.foot = vec!["Settled", "s"]);
    rest(&mut runtime);
    near(top(&runtime, "Settled"), first + 300.0);
    moved(&mut runtime, &["b", "c"]);
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "b"), first + 50.0 * left(frame));
        near(top(&runtime, "Settled"), first + 300.0);
        near(top(&runtime, "s"), first + 350.0);
    }
    rest(&mut runtime);
}

#[test]
fn a_row_from_the_foot_of_a_long_list_goes_to_its_top() {
    let mut runtime = window(&["a", "b", "c", "d", "e", "f"]);
    let first = top(&runtime, "a");
    told(&mut runtime, |page| {
        page.foot = vec!["Settled", "s", "t", "u"];
    });
    rest(&mut runtime);
    near(top(&runtime, "s"), first + 350.0);
    runtime.update(|page, tx| {
        page.rows.insert(0, "s");
        page.foot = vec!["Settled", "t", "u"];
        page.news.ask((), tx, list::curve());
    });
    let mut pictures = 0;
    for frame in 0..12 {
        frames(&mut runtime, 1);
        let on = 50.0 * (1.0 - left(frame));
        near(top(&runtime, "a"), first + on);
        near(top(&runtime, "Settled"), first + 300.0 + on);
        // Its own place is taken by the row that comes above.
        near(top(&runtime, "t"), first + 400.0);
        pictures += usize::from(leaves(&runtime, "s").is_some());
    }
    assert!((1..4).contains(&pictures), "{pictures}");
    rest(&mut runtime);
    near(top(&runtime, "s"), first);
    // The other way it is in another part of the list: it fades, though it goes one place only.
    runtime.update(|page, tx| {
        page.rows = vec!["s", "a", "b", "c", "d", "e"];
        page.foot = vec!["Settled", "f", "t", "u"];
        page.news.ask((), tx, list::curve());
    });
    frames(&mut runtime, 1);
    assert!(leaves(&runtime, "f").is_some());
    rest(&mut runtime);
}

/// Rune draws the window again before it shows it, where a list learns how high its new rows are.
#[test]
fn what_was_asked_for_is_there_until_the_drawing_is_over() {
    let mut runtime = window(&["a"]);
    runtime.update(|page, tx| {
        page.news.ask((), tx, list::curve());
        assert!(!page.news.asked(&()));
        for _ in 0..2 {
            page.news.begin();
            assert!(page.news.asked(&()));
        }
        page.news.over();
        page.news.begin();
        assert!(!page.news.asked(&()));
        // What is heard twice before it is drawn is not lost.
        page.news.ask((), tx, list::curve());
        page.news.over();
        page.news.begin();
        assert!(page.news.asked(&()));
    });
}

#[test]
fn a_list_that_changes_again_goes_on_from_where_it_is_seen() {
    let mut runtime = window(&["a", "b", "c"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["a", "c"]);
    frames(&mut runtime, 4);
    let on_its_way = top(&runtime, "c");
    assert!(on_its_way > first + 55.0 && on_its_way < first + 95.0);
    moved(&mut runtime, &["a", "b", "c"]);
    frames(&mut runtime, 1);
    near(top(&runtime, "c"), on_its_way);
    frames(&mut runtime, 9);
    near(top(&runtime, "c"), first + 100.0);
    rest(&mut runtime);
}

#[test]
fn a_row_that_goes_across_the_others_or_far_fades() {
    let mut runtime = window(&["a", "b", "c", "d"]);
    let first = top(&runtime, "a");
    moved(&mut runtime, &["d", "a", "b", "c"]);
    for frame in 0..12 {
        frames(&mut runtime, 1);
        for (at, name) in ["a", "b", "c"].into_iter().enumerate() {
            near(
                top(&runtime, name),
                first + 50.0 * (at as f32 + 1.0) - 50.0 * left(frame),
            );
        }
        let all = runtime.elements().into_iter();
        for one in all.filter(|one| one.label.as_deref() == Some("d")) {
            let place = if one.exiting { first + 150.0 } else { first };
            assert!(
                one.opacity == 0.0 || (one.rect[1] - place).abs() < 41.0,
                "{one:?}"
            );
        }
    }
    rest(&mut runtime);
    // Two places up is too far for a slide.
    moved(&mut runtime, &["b", "c"]);
    frames(&mut runtime, 1);
    let two = { runtime.elements().into_iter() }
        .filter(|one| one.label.as_deref() == Some("b"))
        .count();
    assert_eq!(two, 2);
    rest(&mut runtime);
    near(top(&runtime, "b"), first);
}

/// How much of a row is drawn, from its top to its end: what is cut off is not counted.
fn drawn(runtime: &mut Runtime<Page>, name: &str) -> f32 {
    let all = runtime.elements();
    let row = { all.iter() }.position(|one| one.label.as_deref() == Some(name));
    let Some(row) = row else { return 0.0 };
    let frame = runtime.frame_snapshot(0.0);
    // From where to where is drawn, for each thing that is open.
    let mut open = vec![[f32::MIN, f32::MAX]];
    for command in &frame.snapshot.commands {
        let within = *open.last().expect("the window");
        let cut = |[_, top, _, height]: [f32; 4]| [within[0].max(top), within[1].min(top + height)];
        match command {
            PaintCommand::PushClip(shape) => open.push(cut(shape.rect)),
            PaintCommand::PushTransform(_) | PaintCommand::PushOpacityGroup(_) => open.push(within),
            PaintCommand::Pop => {
                open.pop();
            }
            PaintCommand::Fill {
                element_index,
                shape,
                ..
            } if *element_index == Some(row) => {
                let [from, to] = cut(shape.rect);
                return (to - from).max(0.0);
            }
            _ => {}
        }
    }
    0.0
}

/// A row that leaves fades before one's eyes: it is not cut off with its room, which is gone.
#[test]
fn a_row_that_leaves_is_drawn_whole_while_it_fades() {
    let mut runtime = window(&["a", "b", "c", "d"]);
    near(drawn(&mut runtime, "b"), 50.0);
    moved(&mut runtime, &["a", "c", "d"]);
    for frame in 0..2 {
        frames(&mut runtime, 1);
        let ([_, _, seen], leaves) = row(&runtime, "b").expect("it leaves");
        assert!(leaves && seen > 0.05, "{frame}: {seen}");
        near(drawn(&mut runtime, "b"), 50.0);
    }
    rest(&mut runtime);
    near(drawn(&mut runtime, "b"), 0.0);
}

/// Low rows among tall ones slide as far as those do.
#[test]
fn a_row_that_counts_as_taller_slides_further() {
    let mut runtime = window(&["c", "d", "e"]);
    told(&mut runtime, |page| page.reach = 80.0);
    rest(&mut runtime);
    let first = top(&runtime, "c");
    moved(&mut runtime, &["a", "b", "c", "d", "e"]);
    for frame in 0..12 {
        frames(&mut runtime, 1);
        for (at, name) in ["c", "d", "e"].into_iter().enumerate() {
            let ([is, _, seen], leaves) = row(&runtime, name).expect("the row");
            assert!(!leaves && seen > 0.99, "{name}, {frame}: {seen}");
            near(is, first + 50.0 * (at as f32 + 2.0) - 100.0 * left(frame));
        }
    }
    rest(&mut runtime);
}

const NAMES: [&str; 20] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19",
];

/// Once it is sent to a row, a list is there at once: the way to it is none that its rows glide.
#[test]
fn a_list_that_is_sent_to_a_row_as_others_change_is_whole_in_every_frame() {
    let mut runtime = window(&NAMES);
    let first = top(&runtime, "0");
    let sent = |runtime: &mut Runtime<Page>, rows: &[&'static str], foot: &[&'static str], to| {
        runtime.update(|page, tx| {
            page.rows = rows.to_vec();
            page.foot = foot.to_vec();
            page.news.ask((), tx, list::curve());
            page.list.jumps();
            tx.scroll_into_view_in("scroll", to);
        });
    };
    // It goes 100 down to "8", and what is below the new row makes room for it.
    let mut with = NAMES.to_vec();
    with.insert(4, "x");
    sent(&mut runtime, &with, &[], "8");
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "2"), first);
        near(top(&runtime, "3"), first + 50.0);
        near(top(&runtime, "5"), first + 200.0 - 50.0 * left(frame));
        near(top(&runtime, "8"), first + 350.0 - 50.0 * left(frame));
    }
    rest(&mut runtime);
    // To its end, where nothing was in sight before.
    sent(&mut runtime, &NAMES, &["Working", "w"], "w");
    for _ in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "14"), first);
        near(top(&runtime, "19"), first + 250.0);
        near(top(&runtime, "Working"), first + 300.0);
    }
    rest(&mut runtime);
    near(top(&runtime, "w"), first + 350.0);
}

/// The row that is cut at the top holds the list, and not the first whole one: where that leaves as
/// the list is sent to a row that is in sight already, nothing above it moves.
#[test]
fn a_list_that_is_sent_to_a_row_in_sight_is_held_by_the_row_that_is_cut() {
    let mut runtime = window(&NAMES);
    let first = top(&runtime, "0");
    runtime.update(|_, tx| tx.scroll_to_instant("scroll", 0.0, 220.0));
    rest(&mut runtime);
    near(top(&runtime, "4"), first - 20.0);
    runtime.update(|page, tx| {
        page.rows.retain(|name| *name != "5");
        page.news.ask((), tx, list::curve());
        page.list.jumps();
        tx.scroll_into_view_in("scroll", "8");
    });
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "4"), first - 20.0);
        near(top(&runtime, "6"), first + 30.0 + 50.0 * left(frame));
        near(top(&runtime, "8"), first + 130.0 + 50.0 * left(frame));
    }
    rest(&mut runtime);
}

/// The first row in sight goes to the foot, be it cut at the top or whole. The list does not go with
/// it: it would be far from there for all the others, and they would fade out and in.
#[test]
fn the_first_row_in_sight_goes_to_the_foot_alone() {
    for (scrolled, goes) in [(220.0, "4"), (200.0, "4"), (220.0, "5")] {
        let names = &NAMES[..14];
        let mut runtime = window(names);
        told(&mut runtime, |page| page.foot = vec!["Settled", "s"]);
        rest(&mut runtime);
        runtime.update(|_, tx| tx.scroll_to_instant("scroll", 0.0, scrolled));
        rest(&mut runtime);
        let stands = top(&runtime, "7");
        runtime.update(|page, tx| {
            page.rows.retain(|name| *name != goes);
            page.foot = vec!["Settled", goes, "s"];
            page.news.ask((), tx, list::curve());
        });
        // Below the one that holds the list now they close up, if it stands above the gap.
        let gap = if goes == "5" { 50.0 } else { 0.0 };
        for frame in 0..12 {
            frames(&mut runtime, 1);
            for (at, name) in ["6", "7", "8", "9"].into_iter().enumerate() {
                let ([is, _, seen], leaves) = row(&runtime, name).expect("the row");
                assert!(!leaves && seen > 0.99, "{name}, frame {frame}: {seen}");
                near(
                    is,
                    stands + 50.0 * (at as f32 - 1.0) - gap + gap * left(frame),
                );
            }
        }
        rest(&mut runtime);
    }
}

#[test]
fn a_list_that_is_scrolled_down_stays_under_the_eyes() {
    let mut runtime = window(&NAMES);
    runtime.update(|_, tx| tx.scroll_to_instant("scroll", 0.0, 220.0));
    rest(&mut runtime);
    let stands = top(&runtime, "6");
    // Above what is seen: nothing seen moves, in any picture.
    let without: Vec<_> = NAMES.into_iter().filter(|name| *name != "2").collect();
    moved(&mut runtime, &without);
    for _ in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "6"), stands);
        near(top(&runtime, "9"), stands + 150.0);
    }
    // At its end the viewport gives way, and what is seen comes along instead of jumping.
    runtime.update(|_, tx| tx.scroll_to_bottom_instant("scroll"));
    rest(&mut runtime);
    let stands = top(&runtime, "17");
    let without: Vec<_> = without.into_iter().filter(|name| *name != "18").collect();
    moved(&mut runtime, &without);
    let mut before = stands;
    for frame in 0..12 {
        frames(&mut runtime, 1);
        near(top(&runtime, "17"), stands + 50.0 - 50.0 * left(frame));
        assert!(top(&runtime, "17") >= before - 0.1);
        before = top(&runtime, "17");
    }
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

struct Floats {
    kit: Kit,
    open: bool,
    chosen: u32,
}

fn floating(page: &Floats, _: &mut Cx<Floats>) -> El {
    let trigger = col()
        .key("trigger")
        .size(80.0, 28.0)
        .absolute(20.0, 50.0)
        .on_press(|page: &mut Floats| page.open = !page.open);
    let under = col()
        .key("under")
        .size(400.0, 500.0)
        .on_press(|page: &mut Floats| page.chosen += 100);
    // What the popover is opened from stands in a box smaller than it, which cuts what is in it.
    let mut room = col()
        .key("room")
        .absolute(0.0, 450.0)
        .size(150.0, 150.0)
        .clip_rounded(0.0)
        .child(trigger);
    let window = col().w_full().h_full().child(under);
    if !page.open {
        return window.child(room).child(popover::layer());
    }
    let at = popover::At {
        anchor: "trigger".into(),
        side: Side::Top,
        align: Align::Start,
    };
    let panel = popover::popover::<Floats>(paint(&page.kit), at, "menu")
        .key("panel")
        .w(200.0)
        .h(100.0)
        .child(
            col()
                .key("row")
                .h(28.0)
                .on_press(|page: &mut Floats| page.chosen += 1),
        );
    let close = |page: &mut Floats| page.open = false;
    let [left, right, top, bottom] = popover::beyond("beyond", "room", close);
    room = room
        .child(popover::scrim("scrim", "trigger", close))
        .child(popover::float("over", [left, right, top, bottom, panel]));
    window.child(room).child(popover::layer())
}

fn floats() -> Runtime<Floats> {
    let spec = AppSpec::new("floats", (400.0, 600.0), || unreachable!(), floating);
    let host = Host::new_with(spec, move || Floats {
        kit: Kit::from_palette(PaletteSeed {
            bg: color("#f5f5f5"),
            fg: Color::BLACK,
            accent: color("#1b4ed8"),
        }),
        open: false,
        chosen: 0,
    });
    let mut runtime = host.headless_runtime((400.0, 600.0), Env::new(false, 1.0));
    while runtime.frame(FRAME) {}
    runtime
}

/// The panel's top, how much of it is seen, and whether it is leaving.
fn panel(runtime: &Runtime<Floats>) -> Option<(f32, f32, bool)> {
    let mut all = runtime.elements().into_iter();
    let panel = all.find(|one| one.key.as_deref() == Some("panel"))?;
    Some((panel.rect[1], panel.opacity, panel.exiting))
}

fn still_rest(runtime: &mut Runtime<Floats>) {
    for _ in 0..60 {
        if !runtime.frame(FRAME) {
            assert!(!runtime.animating());
            // Nor does it wait to be woken for a start that is put off.
            assert!(runtime.next_wake().is_none());
            return;
        }
    }
    panic!("it never comes to rest");
}

#[test]
fn a_popover_floats_and_fades_in_and_out() {
    let mut runtime = floats();
    let under = |runtime: &Runtime<Floats>| runtime.find("under").expect("what is under");
    let before = under(&runtime);
    runtime.click("trigger");
    runtime.frame(FRAME);
    let (_, first, _) = panel(&runtime).expect("it is there");
    assert!(first < 0.5, "{first}");
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    let (_, half, _) = panel(&runtime).expect("it is there");
    assert!(half > first && half < 1.0, "{half}");
    still_rest(&mut runtime);
    let (top, seen, _) = panel(&runtime).expect("it is there");
    assert_eq!(seen, 1.0);
    // Over the trigger, and nothing has made room for it.
    assert!((top - (500.0 - 4.0 - 100.0)).abs() < 0.5, "{top}");
    assert_eq!(under(&runtime), before);
    runtime.click("scrim");
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    let (_, seen, leaving) = panel(&runtime).expect("it is seen leaving");
    assert!(leaving && seen < 1.0, "{seen}");
    still_rest(&mut runtime);
    assert!(panel(&runtime).is_none());
}

#[test]
fn an_empty_place_of_a_popover_takes_the_press() {
    let mut runtime = floats();
    runtime.click("trigger");
    still_rest(&mut runtime);
    // Under its one row the panel is empty, and lies over what can be pressed.
    let (top, ..) = panel(&runtime).expect("it is there");
    press(&mut runtime, 100.0, top + 70.0);
    assert_eq!(runtime.state.chosen, 0);
    assert!(runtime.state.open);
    // Its row stands above the box its button is in, which does not cut it.
    assert!(top + 14.0 < 450.0);
    press(&mut runtime, 180.0, top + 14.0);
    assert_eq!(runtime.state.chosen, 1);
    runtime.state.chosen = 0;
    press(&mut runtime, 300.0, 200.0);
    assert_eq!(runtime.state.chosen, 0, "a press beside it only closes it");
    assert!(!runtime.state.open);
}

#[test]
fn a_popover_that_leaves_takes_no_press() {
    let mut runtime = floats();
    runtime.click("trigger");
    still_rest(&mut runtime);
    let (top, ..) = panel(&runtime).expect("it is there");
    runtime.click("scrim");
    runtime.frame(FRAME);
    assert!(panel(&runtime).expect("it is seen leaving").2);
    press(&mut runtime, 100.0, top + 14.0);
    // The press has gone to what is under it, not to the row that leaves.
    assert_eq!(runtime.state.chosen, 100);
}

#[test]
fn with_reduced_motion_a_popover_does_not_grow() {
    let mut runtime = floats();
    runtime.set_system_reduced_motion(true);
    runtime.click("trigger");
    runtime.frame(FRAME);
    let (top, ..) = panel(&runtime).expect("it is there");
    assert!((top - 396.0).abs() < 0.5, "{top}");
    still_rest(&mut runtime);
}

fn press<A: 'static>(runtime: &mut Runtime<A>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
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

/// Two buttons of one key, each in a place of its own, and the box with the name of its place: the
/// button's child in the first, round the button in the second, and none in the third.
fn twins(page: &Twins, _: &mut Cx<Twins>) -> El {
    let places = [("a", "opens:a"), ("b", "opens:b"), ("c", "opens-c")];
    let rows = places.into_iter().enumerate().map(|(at, (place, name))| {
        let key = if at == 2 { name } else { "opens" };
        let button = col()
            .key(key)
            .size(80.0, 28.0)
            .focusable(true)
            .on_press(move |page: &mut Twins| page.open = Some(at));
        let mark = col().key(name);
        let button = match at {
            0 => button.child(mark.absolute(0.0, 0.0).w_full().h_full()),
            1 => mark.child(button),
            _ => button,
        };
        let open = page.open == Some(at);
        let layer = open.then(|| {
            popover::scrim_back("scrim", name, |page: &mut Twins| {
                page.open = None;
                page.closed += 1;
            })
        });
        col().key(place).child(button).children(layer)
    });
    col().w_full().h_full().gap(40.0).children(rows)
}

#[derive(Default)]
struct Twins {
    open: Option<usize>,
    closed: u32,
}

#[test]
fn a_second_press_on_the_button_closes_and_leaves_the_keyboard_on_that_button() {
    let spec = AppSpec::new("twins", (400.0, 600.0), || unreachable!(), twins);
    let host = Host::new_with(spec, Twins::default);
    let mut runtime = host.headless_runtime((400.0, 600.0), Env::new(false, 1.0));
    while runtime.frame(FRAME) {}
    for (at, button) in ["a/opens", "b/opens:b/opens", "c/opens-c"]
        .into_iter()
        .enumerate()
    {
        let (x, y) = runtime.find(button).expect("the button");
        press(&mut runtime, x, y);
        assert_eq!(runtime.state.open, Some(at));
        press(&mut runtime, x, y);
        assert_eq!(runtime.state.open, None);
        assert_eq!(runtime.state.closed, at as u32 + 1);
        let held = runtime.elements().into_iter().find(|one| one.focused);
        let held = held.expect("the keyboard is somewhere");
        assert!(
            held.path.ends_with(button),
            "{} and not {button}",
            held.path
        );
        assert!(!held.focus_visible, "{button}: the mouse shows no ring");
        runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
        while runtime.frame(FRAME) {}
        assert_eq!(runtime.state.open, Some(at), "{button}");
        // Beside it: the same.
        press(&mut runtime, 300.0, 500.0);
        assert_eq!(runtime.state.open, None);
        let held = runtime.elements().into_iter().find(|one| one.focused);
        assert!(
            held.is_some_and(|one| one.path.ends_with(button)),
            "{button}"
        );
        runtime.state.closed -= 1;
    }
}
