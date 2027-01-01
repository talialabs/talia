//! One of many icons or colours: what the keys do, what is read aloud, and how many stand in a row.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Key, KeyEvent, Runtime, col, el,
};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::Paint;
use talia_native_parts::picks::{Pick, Picks};

struct Page {
    kit: Kit,
    room: f32,
    on: usize,
    color: usize,
}

/// A sign that is under no heading.
const ELSEWHERE: usize = 20;

const INK: Color = Color::BLACK;

fn view(page: &Page, cx: &mut Cx<Page>) -> El {
    // As the app's window.
    cx.press_on_return();
    let paint = Paint {
        kit: &page.kit,
        ground: Color::WHITE,
        raised: Color::WHITE,
        words: INK,
        muted: INK.alpha(0.6),
        line: INK.alpha(0.1),
        edge: INK.alpha(0.1),
        hover: INK.alpha(0.06),
        input: INK.alpha(0.1),
        red: INK,
        styled: false,
    };
    let pick = |at: usize| {
        let face = el().size(18.0, 18.0);
        Pick::new(
            format!("pick-{at}"),
            format!("Sign {at}"),
            face,
            page.on == at,
        )
        .on_press(move |page: &mut Page| page.on = at)
    };
    // Ten under the first heading, so that its last row is short, and five under the second.
    let mut signs = Picks::new("signs", "Icon", page.room);
    // One that no heading has is above them only while it is chosen.
    if page.on == ELSEWHERE {
        signs = signs.part("Current", [pick(ELSEWHERE)]);
    }
    let signs = signs
        .part("First", (0..10).map(pick))
        .part("Second", (10..15).map(pick));
    let colors = (0..18).map(|at| {
        let on = page.color == at;
        Pick::color(format!("color-{at}"), format!("Color {at}"), INK, on)
            .on_press(move |page: &mut Page| page.color = at)
    });
    let colors = Picks::colors("colors", "Color", page.room).picks(colors);
    col().w_full().h_full().items_start().child(
        col()
            .w(page.room)
            .gap(8.0)
            .child(signs.build(paint))
            .child(colors.build(paint)),
    )
}

fn window(room: f32) -> Runtime<Page> {
    let spec = AppSpec::new("picks", (500.0, 600.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || Page {
        kit: Kit::from_palette(PaletteSeed {
            bg: Color::WHITE,
            fg: INK,
            accent: INK,
        }),
        room,
        on: 1,
        color: 0,
    });
    let mut runtime = host.headless_runtime((500.0, 600.0), Env::new(false, 1.0));
    rest(&mut runtime);
    runtime
}

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..90 {
        if !runtime.frame(1.0 / 60.0) && runtime.next_wake().is_none() {
            return;
        }
    }
    panic!("it never comes to rest");
}

fn press(runtime: &mut Runtime<Page>, key: Key) {
    runtime.key(KeyEvent::from(key));
    rest(runtime);
}

fn at(runtime: &Runtime<Page>) -> String {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| one.focused).and_then(|one| one.key);
    one.expect("the keyboard is on one")
}

fn of(runtime: &Runtime<Page>, key: &str) -> Vec<ElementInfo> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.key.as_deref().is_some_and(|one| one.starts_with(key)))
        .collect()
}

#[test]
fn the_arrows_go_along_the_rows_and_columns_and_choose_nothing() {
    // Eight in a row: 0 to 7, 8 and 9, and under the second heading 10 to 14.
    let mut runtime = window(400.0);
    press(&mut runtime, Key::Tab);
    assert_eq!(at(&runtime), "pick-1", "the chosen one");
    for (key, next) in [
        (Key::Down, "pick-9"),
        (Key::Down, "pick-11"),
        // There is nothing below.
        (Key::Down, "pick-11"),
        (Key::Right, "pick-12"),
        // The row above is shorter.
        (Key::Up, "pick-9"),
        (Key::Left, "pick-8"),
        (Key::Left, "pick-7"),
        (Key::Home, "pick-0"),
        (Key::Up, "pick-0"),
        (Key::End, "pick-14"),
    ] {
        press(&mut runtime, key.clone());
        assert_eq!(at(&runtime), next, "{key:?}");
    }
    assert_eq!(runtime.state.on, 1);
    press(&mut runtime, Key::Text(" ".to_owned()));
    assert_eq!(runtime.state.on, 14);
    press(&mut runtime, Key::Home);
    press(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.on, 0);
    // All of the signs are one stop.
    press(&mut runtime, Key::Tab);
    assert_eq!(at(&runtime), "color-0");
}

#[test]
fn the_arrows_stop_at_the_edges() {
    let mut runtime = window(400.0);
    press(&mut runtime, Key::Tab);
    for (key, next) in [
        (Key::Home, "pick-0"),
        (Key::Left, "pick-0"),
        (Key::End, "pick-14"),
        (Key::Right, "pick-14"),
    ] {
        press(&mut runtime, key.clone());
        assert_eq!(at(&runtime), next, "{key:?}");
    }
}

#[test]
fn the_keyboard_keeps_its_place_when_a_part_above_goes() {
    let mut runtime = window(400.0);
    runtime.update(|page, _| page.on = ELSEWHERE);
    rest(&mut runtime);
    press(&mut runtime, Key::Tab);
    assert_eq!(at(&runtime), "pick-20");
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Right);
    assert_eq!(at(&runtime), "pick-1");
    press(&mut runtime, Key::Text(" ".to_owned()));
    assert_eq!(runtime.state.on, 1);
    assert!(of(&runtime, "pick-20").iter().all(|one| one.exiting));
    assert_eq!(at(&runtime), "pick-1");
    press(&mut runtime, Key::Right);
    assert_eq!(at(&runtime), "pick-2");
}

#[test]
fn each_has_a_name_and_says_whether_it_is_chosen() {
    let runtime = window(400.0);
    let signs = of(&runtime, "pick-");
    assert_eq!(signs.len(), 15);
    for (at, one) in signs.iter().enumerate() {
        assert_eq!(one.role, "radio");
        let name = format!("Sign {at}");
        assert_eq!(one.accessible_name.as_deref(), Some(name.as_str()));
        assert_eq!(one.help.as_deref(), Some(name.as_str()));
        let framed = one.border_color.is_some_and(|line| line.a > 0.9);
        assert_eq!(framed, at == 1, "{name}");
    }
    // The chosen sign and the chosen color.
    let tree = runtime.accessibility_tree();
    let on = { tree.nodes.iter() }
        .filter(|(_, node)| format!("{:?}", node.toggled()) == "Some(True)")
        .count();
    assert_eq!(on, 2);
    let group = of(&runtime, "signs").remove(0);
    let group = (group.role, group.accessible_name);
    assert_eq!(group, ("radiogroup", Some("Icon".to_owned())));
}

#[test]
fn as_many_stand_in_a_row_as_have_place() {
    for (room, signs, colors) in [(400.0, 8, 18), (326.0, 7, 9), (230.0, 5, 9)] {
        let runtime = window(room);
        let in_first = |key: &str| {
            let all = of(&runtime, key);
            let top = all[0].rect[1];
            let last = all.iter().map(|one| one.rect[0] + one.rect[2]);
            let last = last.fold(0.0, f32::max);
            assert!(last <= room + 0.5, "{key} end at {last} in {room}");
            let row = all.iter().filter(|one| (one.rect[1] - top).abs() < 1.0);
            row.count()
        };
        assert_eq!(in_first("pick-"), signs, "{room}");
        assert_eq!(in_first("color-"), colors, "{room}");
    }
    // Those in a short row are as wide as the others.
    let all = of(&window(400.0), "pick-");
    assert!((all[0].rect[2] - all[9].rect[2]).abs() < 0.5);
}
