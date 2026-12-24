//! What a person sees of each part's movement, on Rune's own clock.

use rune::{App as Host, AppSpec, Color, Cx, El, Env, Runtime, col};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::news::News;
use talia_native_parts::{Paint, list, switch};

struct Page {
    kit: Kit,
    on: bool,
    rows: Vec<&'static str>,
    news: News<()>,
}

fn paint(kit: &Kit) -> Paint<'_> {
    Paint {
        kit,
        ground: color("#f5f5f5"),
        raised: Color::WHITE,
        words: Color::BLACK,
        muted: color("#636363"),
        line: color("#e2e2e2"),
        hover: Color::BLACK.alpha(0.06),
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
    let window = col()
        .w_full()
        .h_full()
        .child(
            switch::switch(paint(&page.kit), page.on)
                .key("switch")
                .label("Tide"),
        )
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
        kit: Kit::from_palette(PaletteSeed {
            bg: color("#f5f5f5"),
            fg: Color::BLACK,
            accent: color("#1b4ed8"),
        }),
        on: false,
        rows,
        news: News::default(),
    });
    let mut runtime = host.headless_runtime((400.0, 600.0), Env::new(false, 1.0));
    while runtime.frame(FRAME) {}
    runtime
}

const FRAME: f64 = 1.0 / 60.0;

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
        if !runtime.frame(FRAME) {
            assert!(!runtime.animating());
            return;
        }
    }
    panic!("it never comes to rest");
}

#[test]
fn the_knob_takes_its_time_without_a_press() {
    let mut runtime = window(&[]);
    let [off, on] = [2.0, 16.0];
    assert_eq!(knob(&runtime), off);
    told(&mut runtime, |page| page.on = true);
    frames(&mut runtime, 1);
    let first = knob(&runtime);
    assert!(first > off && first < 6.0, "{first}");
    frames(&mut runtime, 4);
    let half = knob(&runtime);
    assert!(half > 10.0 && half < on, "{half}");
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
    assert_eq!(knob(&runtime), 16.0);
    rest(&mut runtime);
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
