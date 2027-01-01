//! Cards two beside each other: their widths, their places, and the keys between them. What one card
//! is like is in `choices.rs`, beside the segments and chips it is measured with.

use rune::{App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Key, KeyEvent, Runtime, col};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::choice_card::{ChoiceCard, one_of, two_across};
use talia_native_parts::{Paint, values};

struct Page {
    kit: Kit,
    room: f32,
    says: Vec<&'static str>,
    on: usize,
    dimmed: bool,
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = Paint {
        kit: &page.kit,
        ground: Color::WHITE,
        raised: Color::WHITE,
        words: Color::BLACK,
        muted: Color::BLACK,
        line: Color::BLACK,
        hover: Color::BLACK.alpha(0.06),
        input: Color::BLACK,
        red: Color::BLACK,
        styled: false,
    };
    let cards = page.says.iter().enumerate().map(|(at, words)| {
        ChoiceCard::new(*words, page.on == at)
            .dimmed(page.dimmed && at == 1)
            .on_press(move |page: &mut Page| page.on = at)
            .build(paint)
            .key(format!("card-{at}"))
    });
    let around = one_of("Which", two_across(cards).key("cards").w_full());
    let room = col().w(page.room).child(around);
    col().w_full().h_full().items_start().child(room)
}

fn window(room: f32, says: &[&'static str]) -> Runtime<Page> {
    const SIZE: (f32, f32) = (600.0, 600.0);
    let says = says.to_vec();
    let spec = AppSpec::new("cards", SIZE, || unreachable!(), view);
    let host = Host::new_with(spec, move || Page {
        kit: Kit::from_palette(PaletteSeed {
            bg: Color::WHITE,
            fg: Color::BLACK,
            accent: Color::BLACK,
        }),
        room,
        says: says.clone(),
        on: 0,
        dimmed: false,
    });
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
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

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

fn same(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.5
}

#[test]
fn they_stand_two_to_a_line_and_all_are_as_wide() {
    for room in [300.0, 440.0, 560.0] {
        for count in [1, 2, 3, 4] {
            let says = ["Poke", "ChatGPT", "Claude", "Muse"];
            let runtime = window(room, &says[..count]);
            let all = found(&runtime, "cards").rect;
            for at in 0..count {
                let [x, y, wide, _] = found(&runtime, &format!("card-{at}")).rect;
                let what = format!("{room} wide, card {at} of {count}");
                assert!(
                    same(wide, (room - values::CHOICE_APART) / 2.0),
                    "{what}: {wide}"
                );
                let second = at % 2 == 1;
                let left = if second { all[0] + room - wide } else { all[0] };
                assert!(same(x, left), "{what}: {x}");
                let line = (at / 2) as f32 * (values::CHOICE_HIGH + values::CHOICE_APART);
                assert!(same(y, all[1] + line), "{what}: {y}");
            }
        }
    }
}

#[test]
fn a_long_name_makes_the_card_beside_it_as_high() {
    // A dialog in a window of 400 has this room, and the longest name of an app stands in one line.
    let runtime = window(328.0, &["Poke", "Hermes Agent"]);
    assert!(same(found(&runtime, "card-1").rect[3], values::CHOICE_HIGH));
    let says = ["Poke", "A name that does not fit beside the tick at all"];
    let runtime = window(300.0, &says);
    let [short, long] = ["card-0", "card-1"].map(|key| found(&runtime, key).rect);
    assert!(long[3] > values::CHOICE_HIGH, "{long:?}");
    assert!(same(short[3], long[3]), "{short:?} {long:?}");
    assert!(same(short[2], long[2]), "{short:?} {long:?}");
}

#[test]
fn the_keyboard_stays_on_its_card_when_another_comes() {
    let mut runtime = window(440.0, &["Poke", "Claude", "Muse"]);
    runtime.update(|_, tx| tx.focus("card-0", true));
    rest(&mut runtime);
    for (key, now) in [
        (Key::Right, 1),
        (Key::Down, 2),
        (Key::Home, 0),
        (Key::End, 2),
    ] {
        runtime.key(KeyEvent::from(key));
        rest(&mut runtime);
        assert_eq!(runtime.state.on, now);
        assert!(found(&runtime, &format!("card-{now}")).focused);
    }
    runtime.update(|page, _| page.says.push("ChatGPT"));
    rest(&mut runtime);
    assert!(found(&runtime, "card-2").focused);
}

/// As the name of a machine that is its address.
#[test]
fn a_long_name_without_a_space_stays_beside_the_tick() {
    let name = "lighthouse-keeper-in-the-harbour.tail.example.invalid";
    let runtime = window(328.0, &[name, "Poke"]);
    let card = found(&runtime, "card-0").rect;
    let all = runtime.elements().into_iter();
    let words = all
        .filter(|one| one.text.as_deref() == Some(name))
        .map(|one| one.rect)
        .next()
        .expect("its name");
    let tick = values::CHOICE_PAD_WIDE + 1.0 + values::SIGN_LARGE;
    let end = card[0] + card[2] - tick - values::CHOICE_GAP;
    assert!(words[0] + words[2] <= end + 0.5, "{words:?} in {card:?}");
    assert!(card[3] > values::CHOICE_HIGH, "{card:?}");
    assert!(same(card[2], found(&runtime, "card-1").rect[2]));
}

#[test]
fn a_dimmed_one_is_pressed_all_the_same() {
    let mut runtime = window(440.0, &["Poke", "Claude"]);
    runtime.update(|page, _| page.dimmed = true);
    rest(&mut runtime);
    let card = found(&runtime, "card-1");
    assert!((card.opacity - values::DIMMED).abs() < 0.01);
    assert!(!card.disabled && card.focusable);
    runtime.click("card-1");
    assert_eq!(runtime.state.on, 1);
}
