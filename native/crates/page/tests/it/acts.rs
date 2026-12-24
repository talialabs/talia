//! What a person does to a page, and what the page asks of the app for it.

use std::time::Duration;

use talia_native_page::{Held, Input, Mouse, Page, Painter, Size, Told};

use crate::{LAMPS, open, page, place};

fn at(x: f64, y: f64) -> Mouse {
    #[expect(clippy::cast_possible_truncation, reason = "a place on a page")]
    let (x, y) = (x as f32, y as f32);
    Mouse {
        x,
        y,
        ..Mouse::default()
    }
}

fn middle([x, y, w, h]: [f64; 4]) -> Mouse {
    at(x + w / 2.0, y + h / 2.0)
}

fn hover(page: &mut Page, mouse: Mouse) -> Vec<Told> {
    page.input(Input::Move(mouse), Duration::from_millis(10));
    page.told()
}

fn click(page: &mut Page, mouse: Mouse) -> Vec<Told> {
    let now = Duration::from_millis(20);
    let down = Mouse {
        buttons: 1,
        ..mouse
    };
    page.input(Input::Move(mouse), now);
    page.input(Input::Down(down, 0), now);
    page.input(Input::Up(mouse, 0), now);
    page.told()
}

fn press(page: &mut Page, key: &str, text: Option<&str>, held: Held) {
    for down in [true, false] {
        let key = Input::Key {
            down,
            key: key.to_owned(),
            code: String::new(),
            text: text.filter(|_| down).map(str::to_owned),
            again: false,
            held,
        };
        page.input(key, Duration::from_millis(40));
    }
}

fn words(page: &mut Page, id: &str) -> String {
    page.text(id).expect("it is there")
}

#[test]
fn a_script_shows_its_words_beside_the_mouse() {
    let mut page = open(LAMPS, 728.0).expect("it is shown");
    let mut painter = Painter::default();
    let mut pixels = Vec::new();
    let tall = page.pixels().1;
    page.paint(&mut painter, 0..tall, &mut pixels);
    let before = pixels.clone();
    page.changes();

    let row = page.places()[13].1;
    hover(&mut page, middle(row));
    assert_eq!(words(&mut page, "tip"), "Hall: 38 h, mostly in the evening");
    let rows = page.changes().expect("something is painted anew");
    assert!(rows.start > 60 && rows.end < tall, "{rows:?}");
    page.paint(&mut painter, 0..tall, &mut pixels);
    assert!(pixels != before);

    page.input(Input::Leave(at(0.0, 0.0)), Duration::from_millis(40));
    page.paint(&mut painter, 0..tall, &mut pixels);
    assert!(pixels == before, "all is as it was");
}

#[test]
fn a_timer_without_a_pause_leaves_one() {
    let mut page = page("<p id=p>0</p><script>setInterval(() => p.textContent++, 0)</script>");
    let due = page.wakes_at().expect("a timer");
    let before = words(&mut page, "p");
    page.tick(due);
    assert!(words(&mut page, "p") != before);
    let next = page.wakes_at().expect("it goes on");
    assert!(next >= due + Duration::from_millis(4), "{due:?} {next:?}");
}

#[test]
fn a_press_of_a_button_runs_its_script() {
    let mut page = open(LAMPS, 728.0).expect("it is shown");
    let button = middle(place(&mut page, "button"));
    assert_eq!(words(&mut page, "sort"), "Sort by name");
    click(&mut page, button);
    assert_eq!(words(&mut page, "sort"), "Sort by hours");
    assert!(words(&mut page, "lamps").starts_with("Desk19 h"));
}

#[test]
fn the_mouse_takes_the_shape_of_what_is_under_it_and_a_title_is_told() {
    let mut page = page("<p>text</p><a href='https://example.com/a'>there</a><b title='why'>x</b>");
    let words = place(&mut page, "p");
    let told = hover(&mut page, at(words[0] + 4.0, words[1] + 10.0));
    assert_eq!(told, [Told::Cursor("text".into())]);
    let link = place(&mut page, "a");
    assert_eq!(
        hover(&mut page, middle(link)),
        [Told::Cursor("pointer".into())]
    );
    let titled = place(&mut page, "b");
    let told = hover(&mut page, middle(titled));
    assert!(told.contains(&Told::Hint(Some("why".into()))), "{told:?}");
    let told = hover(&mut page, middle(link));
    assert!(told.contains(&Told::Hint(None)), "{told:?}");
}

#[test]
fn a_link_is_told_and_not_followed() {
    let mut page = page("<a href='https://example.com/a'>there</a>");
    let link = middle(place(&mut page, "a"));
    let told = click(&mut page, link);
    let url = Told::Link("https://example.com/a".into());
    assert!(told.contains(&url), "{told:?}");
}

#[test]
fn letters_go_into_the_field_that_was_pressed() {
    let mut page = page(
        "<input value='lam' style='width:200px'><p id=p></p>\
         <script>document.querySelector('input').addEventListener('input',\
         (e)=>{document.getElementById('p').textContent=e.target.value})</script>",
    );
    let field = middle(place(&mut page, "input"));
    let told = click(&mut page, field);
    assert!(told.contains(&Told::Typing(true)), "{told:?}");
    press(&mut page, "p", Some("p"), Held::default());
    assert_eq!(words(&mut page, "p"), "lamp");
    page.input(Input::Paste("s on".into()), Duration::from_millis(40));
    assert_eq!(words(&mut page, "p"), "lamps on");
    press(&mut page, "Backspace", None, Held::default());
    assert_eq!(words(&mut page, "p"), "lamps o");
}

#[test]
fn words_are_marked_and_copied() {
    let mut page = page("<p>one two three</p>");
    let [x, y, _, h] = place(&mut page, "p");
    let now = Duration::from_millis(5);
    let (from, to) = (at(x, y + h / 2.0), at(x + 390.0, y + h / 2.0));
    let held = |mouse: Mouse| Mouse {
        buttons: 1,
        ..mouse
    };
    page.input(Input::Move(from), now);
    page.input(Input::Down(held(from), 0), now);
    // The first few pixels may still be a press.
    page.input(Input::Move(held(at(x + 9.0, from.y.into()))), now);
    page.input(Input::Move(held(to)), now);
    page.input(Input::Up(to, 0), now);
    assert_eq!(page.marked().as_deref(), Some("one two three"));
    page.told();
    let control = Held {
        control: true,
        ..Held::default()
    };
    press(&mut page, "c", None, control);
    let told = page.told();
    assert!(
        told.contains(&Told::Copy("one two three".into())),
        "{told:?}"
    );
}

#[test]
fn a_part_scrolls_by_itself_and_says_how_far() {
    let mut page = page(
        "<div style='height:60px;overflow:auto'><p style='height:300px;margin:0'>tall</p></div>",
    );
    let before = page.scrollers();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].room, [0.0, 0.0, 0.0, 240.0]);
    let inside = middle(place(&mut page, "div"));
    page.input(Input::Wheel(inside, 0.0, 100.0), Duration::from_millis(5));
    assert_eq!(page.scrollers()[0].room, [0.0, 0.0, 100.0, 140.0]);
}

#[test]
fn a_page_takes_the_width_it_is_given() {
    let mut page = page("<p>word word word word word word word word word word word word</p>");
    let wide = page.height();
    let size = Size {
        width: 120.0,
        scale: 1.0,
    };
    page.resize(size, Duration::from_millis(5));
    assert_eq!(page.pixels().0, 120);
    assert!(page.height() > wide * 2.0, "{} {wide}", page.height());
}

#[test]
fn a_timer_of_a_page_runs_in_its_own_time() {
    let mut page = page(
        "<p id=p>0</p><script>let n=0;setInterval(()=>{\
         document.getElementById('p').textContent=++n},1000)</script>",
    );
    assert_eq!(words(&mut page, "p"), "0");
    let next = page.wakes_at().expect("a timer");
    assert!(
        next > Duration::from_millis(900) && next <= Duration::from_secs(1),
        "{next:?}"
    );
    page.tick(next);
    assert_eq!(words(&mut page, "p"), "1");
}
