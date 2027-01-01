//! Cards two beside each other: their widths, their places, and the keys between them. What one card
//! is like is in `choices.rs`, beside the segments and chips it is measured with.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Key, KeyEvent, Runtime, col, el, text,
};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::choice_card::{
    ChoiceCard, framed, one_of, picture_card, picture_inside, picture_name_top, pictures,
    two_across,
};
use talia_native_parts::{Paint, values};

struct Page {
    kit: Kit,
    room: f32,
    says: Vec<&'static str>,
    on: usize,
    dimmed: bool,
    /// Each has a picture, and so many stand in a line.
    pictures: Option<u8>,
    /// They are no radios, and each has a button of its own.
    framed: bool,
    /// How often a face was pressed, and a button of its own.
    pressed: [usize; 2],
}

/// How high the pictures are.
const HIGH: f32 = 60.0;

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = Paint {
        kit: &page.kit,
        ground: Color::WHITE,
        raised: Color::WHITE,
        words: Color::BLACK,
        muted: Color::BLACK,
        line: Color::BLACK,
        edge: Color::BLACK,
        hover: Color::BLACK.alpha(0.06),
        input: Color::BLACK,
        red: Color::BLACK,
        styled: false,
    };
    let cards = page.says.iter().enumerate().map(|(at, words)| {
        if page.framed {
            let picture = el().key(format!("picture-{at}")).w_full().h(HIGH);
            let face = col().key(format!("card-{at}"));
            let face = face.child(picture).child(text(*words));
            let face = face.on_press(move |page: &mut Page| {
                page.on = at;
                page.pressed[0] += 1;
            });
            let own = el().key(format!("own-{at}")).size(40.0, 20.0);
            let own = own.on_press(|page: &mut Page| page.pressed[1] += 1);
            let card = framed(paint, page.on == at, face, [own]);
            return card.key(format!("frame-{at}"));
        }
        let card = ChoiceCard::new(*words, page.on == at);
        let card = match page.pictures {
            Some(across) => {
                let wide = picture_inside(picture_card(across, page.room));
                let picture = el().key(format!("picture-{at}")).size(wide, HIGH);
                card.above(picture).about("Default")
            }
            None => card,
        };
        card.dimmed(page.dimmed && at == 1)
            .on_press(move |page: &mut Page| page.on = at)
            .build(paint)
            .key(format!("card-{at}"))
    });
    let cards = match page.pictures {
        Some(across) => pictures(across, page.room, cards),
        None => two_across(cards),
    };
    let around = one_of("Which", cards.key("cards").w_full());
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
        pictures: None,
        framed: false,
        pressed: [0, 0],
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

#[test]
fn cards_with_pictures_fill_the_line_and_stay_when_fewer_fit() {
    let mut runtime = window(560.0, &["Standard", "Flat", "Soft", "Gloss"]);
    for (room, across) in [(560.0, 3), (343.3, 3), (343.3, 2)] {
        runtime.update(move |page, _| {
            page.room = room;
            page.pictures = Some(across);
        });
        rest(&mut runtime);
        let all = found(&runtime, "cards").rect;
        let high = found(&runtime, "card-0").rect[3];
        for at in 0..4 {
            let what = format!("{room} wide, {across} in a line, card {at}");
            let [x, y, wide, _] = found(&runtime, &format!("card-{at}")).rect;
            assert!(same(wide, picture_card(across, room)), "{what}: {wide}");
            let (line, place) = (at / usize::from(across), at % usize::from(across));
            let apart = values::CHOICE_PICTURES_APART;
            assert!(
                same(x, all[0] + place as f32 * (wide + apart)),
                "{what}: {x}"
            );
            assert!(
                same(y, all[1] + line as f32 * (high + apart)),
                "{what}: {y}"
            );
        }
    }
}

#[test]
fn a_picture_is_over_the_name_and_has_the_tick() {
    let mut runtime = window(560.0, &["Standard", "Flat", "Soft"]);
    runtime.update(|page, _| page.pictures = Some(3));
    rest(&mut runtime);
    let inside = |of: [f32; 4], one: [f32; 4]| {
        one[0] >= of[0]
            && one[1] >= of[1]
            && one[0] + one[2] <= of[0] + of[2]
            && one[1] + one[3] <= of[1] + of[3]
    };
    let ticks = |runtime: &Runtime<Page>, at: usize| {
        let picture = found(runtime, &format!("picture-{at}")).rect;
        let all = runtime.elements().into_iter();
        // What is drawn in a colour and is no words, on the picture.
        all.filter(|one| one.text.is_none() && one.text_color.is_some())
            .filter(|one| inside(picture, one.rect))
            .count()
    };
    assert_eq!([0, 1, 2].map(|at| ticks(&runtime, at)), [1, 0, 0]);
    let card = found(&runtime, "card-0").rect;
    let picture = found(&runtime, "picture-0").rect;
    assert!(inside(card, picture), "{card:?} {picture:?}");
    let all = runtime.elements();
    let words = |says: &str| {
        let one = all.iter().find(|one| one.text.as_deref() == Some(says));
        one.unwrap_or_else(|| panic!("no {says}")).rect
    };
    let (name, about) = (words("Standard"), words("Default"));
    assert!(same(name[1] - card[1], picture_name_top(HIGH)), "{name:?}");
    assert!(about[0] >= name[0] + name[2], "in the same line");
    let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
    assert!(same(middle(name), middle(about)), "{name:?} {about:?}");
    // They are raised from the page, and the chosen one is darker than the others.
    let ground = |key: &str| found(&runtime, key).effective_fill.expect("its ground");
    let other = ground("card-1");
    assert!(other.a > 0.999 && other.luminance() > 0.999, "{other:?}");
    assert!(ground("card-0").luminance() < 0.95);
    // The tick goes along, and the cards stay as they are.
    runtime.click("card-2");
    rest(&mut runtime);
    assert_eq!([0, 1, 2].map(|at| ticks(&runtime, at)), [0, 0, 1]);
    assert_eq!(found(&runtime, "card-0").rect, card);
}

#[test]
fn a_card_with_a_button_of_its_own_looks_as_the_others_do() {
    let mut runtime = window(560.0, &["Grove", "Ocean"]);
    runtime.update(|page, _| page.pictures = Some(2));
    rest(&mut runtime);
    let looks = |runtime: &Runtime<Page>, key: &str| {
        let card = found(runtime, key);
        (card.radius, card.border_color, card.effective_fill)
    };
    let radios = ["card-0", "card-1"].map(|key| looks(&runtime, key));
    runtime.update(|page, _| page.framed = true);
    rest(&mut runtime);
    assert_eq!(
        ["frame-0", "frame-1"].map(|key| looks(&runtime, key)),
        radios
    );
    // The own button chooses nothing, and the tick is pressed as the rest of the face is.
    runtime.click("card-1");
    runtime.click("own-0");
    rest(&mut runtime);
    assert_eq!((runtime.state.on, runtime.state.pressed), (1, [1, 1]));
    let [x, y, wide, _] = found(&runtime, "card-1").rect;
    let (x, y) = (x + wide - 12.0, y + 12.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    rest(&mut runtime);
    assert_eq!(runtime.state.pressed, [2, 1]);
}

#[test]
fn one_under_the_pointer_is_not_taken_for_the_chosen_one() {
    let mut runtime = window(440.0, &["Poke", "Claude"]);
    let ground = |runtime: &mut Runtime<Page>, key: &str, over: bool| {
        let [x, y, wide, high] = found(runtime, key).rect;
        let (x, y) = if over {
            (x + wide / 2.0, y + high / 2.0)
        } else {
            (590.0, 590.0)
        };
        runtime.pointer_move(x, y);
        rest(runtime);
        found(runtime, key).effective_fill.map_or(0.0, |one| one.a)
    };
    let chosen = ground(&mut runtime, "card-0", false);
    assert!(chosen > 0.0);
    assert_eq!(ground(&mut runtime, "card-0", true), chosen);
    assert_eq!(ground(&mut runtime, "card-1", false), 0.0);
    let pointed = ground(&mut runtime, "card-1", true);
    assert!(
        pointed > 0.0 && pointed < chosen * 0.8,
        "{pointed} {chosen}"
    );
}
