//! A page that is not what a browser shows says so, the rest of it is shown, and nothing is fetched
//! for one.

use std::time::Duration;

use talia_native_page::{Beside, Bytes, Engine, Look, Page, Size, Unsupported};

use crate::{fonts, open, open_anyway, place, words};

fn refused(body: &str) -> Unsupported {
    let html = format!("<!doctype html><html><head></head><body>{body}</body></html>");
    open(&html, 400.0).err().expect("it is refused")
}

#[test]
fn the_rest_of_such_a_page_is_shown() {
    for (part, what) in [
        ("<video src=x></video>", "video"),
        ("<iframe src='https://example.com'></iframe>", "iframe"),
        (
            "<img src='https://example.com/a.png' width=9 height=9>",
            "img",
        ),
        ("<script>nothing.here()</script>", "p"),
        ("<script>while(true){}</script>", "p"),
        ("<script src='https://example.com/a.js'></script>", "p"),
        (
            "<select><option>a</option><option selected>b</option></select>",
            "select",
        ),
    ] {
        let html = format!(
            "<!doctype html><html><body><p>before</p>{part}\
             <h1 id=h>x</h1><script>document.querySelector('h1').textContent = 'after'</script></body></html>"
        );
        let mut page = open_anyway(&html, 400.0).expect(part);
        assert!(page.lacks().is_some(), "{part}");
        assert_eq!(words(&mut page, "h"), "after", "{part}");
        let [_, _, wide, tall] = place(&mut page, what);
        assert!(wide > 0.0 && tall > 0.0, "{part}: {wide} {tall}");
    }
}

#[test]
fn what_needs_a_browser_is_refused() {
    for body in [
        "<select><option>x</option></select>",
        "<video src=x></video>",
        "<iframe src='https://example.com'></iframe>",
    ] {
        let why = refused(body);
        assert!(matches!(why, Unsupported::Element(_)), "{body}: {why}");
    }
    let why = refused("<style>p{writing-mode:vertical-rl}</style><p>x</p>");
    assert_eq!(why, Unsupported::Style("writing-mode"));
    let why = refused("<style>input::-webkit-slider-thumb{width:9px}</style><input type=range>");
    assert_eq!(why, Unsupported::Style("-webkit-slider-thumb"));
    for kind in ["date", "DATE"] {
        let why = refused(&format!("<input type={kind}>"));
        assert_eq!(why, Unsupported::Element("input type=date".to_owned()));
    }
}

#[test]
fn what_a_script_puts_into_a_page_is_looked_at_too() {
    for part in [
        "<select><option>x</option></select>",
        "<iframe></iframe>",
        "<input type=color>",
        "<style>@container (width > 1px) { p { color: red } }</style>",
    ] {
        let why = refused(&format!(
            "<div id=here></div><script>here.innerHTML = '{part}'</script>"
        ));
        let is_named = matches!(why, Unsupported::Element(_) | Unsupported::Style(_));
        assert!(is_named, "{part}: {why}");
    }
}

#[test]
fn what_is_elsewhere_is_refused_and_not_fetched() {
    let why = refused("<img src='https://example.com/a.png'>");
    assert_eq!(
        why,
        Unsupported::Outside("https://example.com/a.png".to_owned())
    );
    for body in [
        "<script src='//example.com/a'></script>",
        "<img src='//example.com/a'>",
        "<link rel=stylesheet href='//example.com/a'>",
        "<style>p { background: url(//example.com/a) }</style>",
        "<p style='background: url(\"//example.com/a\")'>x</p>",
        "<div id=d></div><script>d.innerHTML = '<img src=//example.com/a>'</script>",
    ] {
        let elsewhere = Unsupported::Outside("//example.com/a".to_owned());
        assert_eq!(refused(body), elsewhere, "{body}");
    }
    open("<a href='//example.com/a'>there</a>", 400.0).expect("it is shown");
}

#[test]
fn a_canvas_that_is_more_than_there_is_is_refused() {
    for (what, needs) in [
        ("getContext('webgl')", "webgl"),
        (
            "getContext('2d').filter = 'blur(2px)'",
            "a filter on a canvas",
        ),
        (
            "width = 99999; c.getContext('2d')",
            "a canvas of 99999 by 150 pixels",
        ),
    ] {
        let why = refused(&format!("<canvas id=c></canvas><script>c.{what}</script>"));
        assert_eq!(why, Unsupported::Outside(needs.to_owned()));
    }
    // The first of these had to go for the last, and is asked for again.
    let why = refused(
        "<canvas id=c></canvas><script>const all = [];\
         for (let i = 0; i < 17; i++) { const one = document.createElement('canvas');\
         one.width = one.height = 2000; one.getContext('2d').fillRect(0, 0, 9, 9);\
         one.getContext('2d').getImageData(0, 0, 1, 1); all.push(one); }\
         c.getContext('2d').drawImage(all[0], 0, 0)</script>",
    );
    let needs = "more canvas than there is room for";
    assert_eq!(why, Unsupported::Outside(needs.to_owned()));
}

/// As a chat's export has it, which was shown without the files that belong to it.
#[test]
fn files_beside_the_page_are_missing_in_a_browser_too() {
    let page = "<head><link rel=stylesheet href='css/style.css'><script src='js/script.js'></script>\
        </head><body onload='CheckLocation()'><img src='photos/1.jpg'><p>x</p>";
    open(page, 400.0).expect("it is shown");
}

#[test]
fn a_script_that_fails_refuses_the_page() {
    let why = refused("<p>x</p><script>nothing.here()</script>");
    assert!(matches!(why, Unsupported::Script(_)), "{why}");
}

#[test]
fn a_script_without_end_is_stopped() {
    let why = refused("<p>x</p><script>while(true){}</script>");
    assert!(matches!(why, Unsupported::Script(_)), "{why}");
}

#[test]
fn a_page_that_is_a_file_gets_what_lies_beside_it() {
    let html = "<!doctype html><p id=p>x</p><script src='a.js'></script>\
        <script src='gone.js'></script><script src='../up.js'></script>\
        <script>fetch('b.txt').then(b => b.text()).then(t => { p.title = t; })</script>";
    let given = |files: &[(&str, Option<&'static str>)], is_all| {
        let one = |&(name, text): &(&str, Option<&'static str>)| {
            (
                name.to_owned(),
                text.map(|text| Bytes::from_static(text.as_bytes())),
            )
        };
        let files = files.iter().map(one).collect();
        let size = Size {
            width: 400.0,
            scale: 1.0,
        };
        let mut engine = Engine::default();
        // The one that waits knows nothing of the file's address.
        engine.prepare();
        let beside = Some(Beside {
            files,
            is_all,
            chapter: None,
        });
        let look = Look::default();
        Page::open_file(
            html,
            beside,
            &look,
            &fonts(),
            &mut engine,
            size,
            Duration::ZERO,
        )
        .expect("it is shown")
    };
    let mut wanted = given(&[], false).wants();
    wanted.sort();
    assert_eq!(wanted, ["a.js", "b.txt", "gone.js", "up.js"]);
    let script = "p.textContent = 'from the file'";
    let files = [
        ("a.js", Some(script)),
        ("b.txt", Some("text")),
        ("gone.js", None),
        ("up.js", None),
    ];
    let mut page = given(&files, false);
    assert!(page.wants().is_empty());
    assert_eq!(words(&mut page, "p"), "from the file");
    assert!(given(&files[..1], true).wants().is_empty());
}
