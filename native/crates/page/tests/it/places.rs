//! Every element of a few pages is where Chromium has it (`tests/pages/record.mjs`), and what a
//! page's own script finds out is what it finds there.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use talia_native_page::{Held, Input, Mouse, Page};

use crate::open;

#[derive(Deserialize)]
struct Recorded {
    height: f64,
    places: Vec<(String, f64, f64, f64, f64)>,
    #[serde(default)]
    said: Vec<String>,
}

/// So far off is the same place: a pixel of a screen that is not sharp.
const NEAR: f64 = 1.0;

/// What cannot be the same, and why not.
fn is_excused(name: &str, tag: &str, at: usize) -> bool {
    match name {
        // The box of an SVG's words is that of their letters here and that of the font there, and
        // what only describes a drawing has none there.
        "drawings" => at > 1,
        // A box that is moved, turned or stretched by `transform` is given as it was before.
        "paint" => (17..=20).contains(&at),
        "layout" => at == 18,
        // Words that `position: relative` moves are drawn where they were.
        "words" => at == 5,
        _ => matches!(tag, "style" | "script"),
    }
}

/// Whether two lines of a page's script say the same. One that is a name, a number and more numbers
/// says how far each of them may be off.
fn is_same(here: &str, there: &str) -> bool {
    let read = |line: &str| {
        let is_number = |word: &str| word.starts_with(|c: char| c.is_ascii_digit());
        let mut spaces = line.match_indices(' ').map(|(at, _)| line.split_at(at + 1));
        let (name, numbers) = spaces.find(|(_, rest)| is_number(rest))?;
        let numbers = numbers.split(' ').map(str::parse);
        let numbers = numbers.collect::<Result<Vec<f64>, _>>().ok()?;
        Some((name.to_owned(), numbers))
    };
    let (Some((name, a)), Some((there_name, b))) = (read(here), read(there)) else {
        return here == there;
    };
    let off = b[0] + 0.001;
    let near = |(a, b): (&f64, &f64)| (a - b).abs() <= off;
    name == there_name && a.len() == b.len() && a.iter().zip(&b).all(near)
}

/// Does to the page what its comment says, as `record.mjs` does there.
fn act(page: &mut Page, html: &str) {
    let acts = html
        .split_once("<!-- acts: ")
        .and_then(|(_, rest)| rest.split_once(" -->"));
    let Some((acts, _)) = acts else {
        return;
    };
    let mut buttons = 0;
    let mut now = Duration::ZERO;
    for (at, act) in (1..).zip(acts.split(", ")) {
        now = Duration::from_millis(at * 100);
        let (kind, rest) = act.split_once(' ').expect("an act and what it is done to");
        if kind == "key" {
            for down in [true, false] {
                let key = Input::Key {
                    down,
                    key: rest.to_owned(),
                    code: rest.to_owned(),
                    text: None,
                    again: false,
                    held: Held::default(),
                };
                page.input(key, now);
            }
            continue;
        }
        let (x, y) = rest.split_once(' ').expect("a place");
        buttons = match kind {
            "down" => 1,
            "up" => 0,
            _ => buttons,
        };
        let mouse = Mouse {
            x: x.parse().expect("a number"),
            y: y.parse().expect("a number"),
            buttons,
            ..Mouse::default()
        };
        let input = match kind {
            "down" => Input::Down(mouse, 0),
            "up" => Input::Up(mouse, 0),
            _ => Input::Move(mouse),
        };
        page.input(input, now);
    }
    // What the page then does by itself.
    let end = now + Duration::from_millis(50);
    while let Some(due) = page.wakes_at().filter(|due| *due <= end) {
        now = due.max(now);
        page.tick(now);
    }
}

fn compare(name: &str, html: &str, recorded: &str) {
    let recorded: BTreeMap<String, Recorded> = serde_json::from_str(recorded).expect("it is JSON");
    for (width, there) in recorded {
        let mut page = open(html, width.parse().expect("a width")).expect("it is shown");
        act(&mut page, html);
        let here = page.places();
        let tags = |all: Vec<&str>| all.join(" ");
        assert_eq!(
            tags(here.iter().map(|(tag, _)| tag.as_str()).collect()).to_lowercase(),
            tags(there.places.iter().map(|one| one.0.as_str()).collect()),
            "{name}"
        );
        let mut off = Vec::new();
        for (at, ((tag, a), (_, x, y, w, h))) in here.iter().zip(&there.places).enumerate() {
            let b = [*x, *y, *w, *h];
            let is_shown = b[2] > 0.0 || b[3] > 0.0;
            let is_near = a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= NEAR);
            if is_shown && !is_near && !is_excused(name, tag, at) {
                off.push(format!("{at} <{tag}> {a:.1?} there {b:.1?}"));
            }
        }
        assert!(off.is_empty(), "{name} {width}:\n{}", off.join("\n"));
        if !there.said.is_empty() {
            let here = page.text("said").expect("it says something");
            let here: Vec<&str> = here.lines().collect();
            let differ = here.iter().zip(&there.said).filter(|(a, b)| !is_same(a, b));
            let differ: Vec<_> = differ.map(|(a, b)| format!("{a}\n  there {b}")).collect();
            assert!(differ.is_empty(), "{name}:\n{}", differ.join("\n"));
            assert_eq!(here.len(), there.said.len());
        }
        let height = f64::from(page.height());
        assert!(
            (height - there.height).abs() <= NEAR,
            "{name} {width} is {height} tall, there {}",
            there.height
        );
    }
}

macro_rules! pages {
    ($($test:ident $file:literal;)*) => {$(
        #[test]
        fn $test() {
            compare(
                $file,
                include_str!(concat!("../pages/", $file, ".html")),
                include_str!(concat!("../pages/", $file, ".json")),
            );
        }
    )*};
}

pages! {
    the_boxes_of_inline_elements "inline";
    words_lists_and_controls "words";
    grids_rows_floats_and_tables "layout";
    painted_boxes "paint";
    drawings "drawings";
    a_page_that_a_script_makes "lamp-hours";
    drawings_on_a_canvas "canvas";
    what_a_person_does_is_heard "events";
    what_a_script_is_told_of_sizes "sizes";
}
