//! A chapter of a book.

use std::time::Duration;

use talia_native_page::{
    BESIDE, Beside, Bytes, Chapter, Engine, Input, Mouse, Page, Size, TALLEST, Told,
};

use crate::{fonts, look, place};

/// The chapter with these files, laid out this wide.
fn chapter(html: &str, chapter: Chapter, files: &[(&str, &'static str)], width: f32) -> Page {
    let files = files.iter();
    let files =
        files.map(|&(name, text)| (name.to_owned(), Some(Bytes::from_static(text.as_bytes()))));
    let beside = Beside {
        files: files.collect(),
        is_all: false,
        chapter: Some(chapter),
    };
    let size = Size { width, scale: 1.0 };
    let mut engine = Engine::default();
    let now = Duration::ZERO;
    Page::open_file(
        html,
        Some(beside),
        &look(),
        &fonts(),
        &mut engine,
        size,
        now,
    )
    .expect("it is shown")
}

fn xhtml() -> Chapter {
    Chapter {
        address: "text/one.xhtml".to_owned(),
        is_xml: true,
        is_plain: true,
        is_fixed: false,
    }
}

const PAGE: &str = "<?xml version='1.0'?><html xmlns='http://www.w3.org/1999/xhtml'><head><title/>\
    <link rel='stylesheet' href='../a.css'/><script>document.body.remove()</script></head>\
    <body><h1 id='top'>One</h1><a id='empty'/><p style='height:900px' onclick='x()'>text\
    <a href='#far'>far</a></p><p><i href='two.xhtml#a'/></p><h2 id='far'>Far</h2>\
    <img src='b.svg'/></body></html>";

fn click(page: &mut Page, tag: &str) -> Vec<Told> {
    let [x, y, w, h] = place(page, tag);
    #[expect(clippy::cast_possible_truncation, reason = "a place on a page")]
    let mut mouse = Mouse {
        x: (x + w / 2.0) as f32,
        y: (y + h / 2.0) as f32,
        ..Mouse::default()
    };
    let now = Duration::from_millis(20);
    page.input(Input::Move(mouse), now);
    mouse.buttons = 1;
    page.input(Input::Down(mouse, 0), now);
    mouse.buttons = 0;
    page.input(Input::Up(mouse, 0), now);
    page.told()
}

#[test]
fn a_chapter_is_read_from_its_place_and_runs_nothing() {
    let mut page = chapter(PAGE, xhtml(), &[], 400.0);
    let mut wanted = page.wants();
    wanted.sort();
    assert_eq!(wanted, ["a.css", "text/b.svg"]);
    // Its script would have taken everything away, and `<title/>` ends where it says.
    assert_eq!(page.text("far").as_deref(), Some("Far"));
    // What came is used: the heading is as tall as the style sheet says.
    let mut page = chapter(PAGE, xhtml(), &[("a.css", "h1{height:300px}")], 400.0);
    assert!((place(&mut page, "h1")[3] - 300.0).abs() < 0.5);
}

#[test]
fn a_link_within_a_chapter_is_told_and_its_place_is_found() {
    let mut page = chapter(
        PAGE.replace("<a id='empty'/>", "").as_str(),
        xhtml(),
        &[],
        400.0,
    );
    let told = click(&mut page, "a");
    let link = format!("{BESIDE}text/one.xhtml#far");
    assert!(told.contains(&Told::Link(link)), "{told:?}");
    let far = place(&mut page, "h2")[1];
    let found = |page: &mut Page, name: &str| {
        page.input(Input::Find(name.to_owned()), Duration::from_millis(30));
        page.told()
    };
    let told = found(&mut page, "far");
    let [Told::Found(Some(top))] = told[..] else {
        panic!("{told:?}");
    };
    assert!(
        (f64::from(top) - far).abs() <= 1.0 && top > 900,
        "{top} {far}"
    );
    assert_eq!(found(&mut page, "gone"), [Told::Found(None)]);
}

#[test]
fn a_mark_with_nothing_in_it_is_where_the_text_after_it_is() {
    let html = PAGE.replace("text", "text <span><i id='within'/></span> more");
    let html = html.replace(
        "<a id='empty'/>",
        "<a id='empty'/> <!-- a --> <a id='second'/>",
    );
    for name in ["empty", "second", "within"] {
        let mut page = chapter(&html, xhtml(), &[], 400.0);
        let there = place(&mut page, "p")[1];
        assert!(there > 10.0, "{there}");
        page.input(Input::Find(name.to_owned()), Duration::from_millis(30));
        let told = page.told();
        let [Told::Found(Some(top))] = told[..] else {
            panic!("{name}: {told:?}");
        };
        assert!(
            (f64::from(top) - there).abs() <= 1.0,
            "{name} {top} {there}"
        );
    }
}

#[test]
fn a_mark_is_looked_for_wherever_it_stands() {
    let head = "<title id='in-head'/><!-- a -->";
    let html = PAGE.replace("<title/>", head).replace(
        "</body>",
        "loose <a id='in-text'/> words <!-- a --><a id='before-comment'/><!-- a --> \
         <div style='display:none'>x<a id='hidden'/>y</div><a id='last'/></body>",
    );
    let mut page = chapter(&html, xhtml(), &[], 400.0);
    for name in ["in-head", "in-text", "before-comment", "hidden", "last"] {
        page.input(Input::Find(name.to_owned()), Duration::from_millis(30));
        let told = page.told();
        assert!(
            matches!(told[..], [Told::Found(Some(_))]),
            "{name}: {told:?}"
        );
    }
}

#[test]
fn a_wide_panel_leaves_a_column_and_a_page_of_its_own_size_has_no_margins() {
    let mut page = chapter(PAGE, xhtml(), &[], 1400.0);
    let [left, _, wide, _] = place(&mut page, "body");
    assert!(left > 300.0 && wide < 721.0, "{left} {wide}");
    let fixed = Chapter {
        is_fixed: true,
        ..xhtml()
    };
    let html = PAGE.replace("<body>", "<body style='margin:0'>");
    let mut page = chapter(&html, fixed, &[], 1400.0);
    assert_eq!(place(&mut page, "body")[0], 0.0);
}

#[test]
fn a_long_chapter_is_there_to_its_end_and_an_endless_one_is_not() {
    let html = |tall: u32| PAGE.replace("height:900px", &format!("height:{tall}px"));
    let page = chapter(&html(200_000), xhtml(), &[], 400.0);
    assert!(page.pixels().1 > 200_000);
    let page = chapter(&html(90_000_000), xhtml(), &[], 400.0);
    assert_eq!(page.pixels().1, TALLEST);
}

#[test]
fn broken_text_is_shown_as_far_as_it_goes() {
    for html in [
        "",
        "<html",
        "<p>a<b>b</p></i>&bogus;&#xFFFFFFFF;<",
        "\0\u{ffff}",
    ] {
        let beside = Beside {
            chapter: Some(xhtml()),
            ..Beside::default()
        };
        let size = Size {
            width: 400.0,
            scale: 1.0,
        };
        let mut engine = Engine::default();
        // Nothing in it is an answer too: it only must not fall over.
        let _ = Page::open_file(
            html,
            Some(beside),
            &look(),
            &fonts(),
            &mut engine,
            size,
            Duration::ZERO,
        );
    }
}
