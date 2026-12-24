//! A page that would not be what a browser shows is refused, and nothing is fetched for one.

use talia_native_page::Unsupported;

use crate::open;

fn refused(body: &str) -> Unsupported {
    let html = format!("<!doctype html><html><head></head><body>{body}</body></html>");
    open(&html, 400.0).err().expect("it is refused")
}

#[test]
fn what_needs_a_browser_is_refused() {
    for body in [
        "<canvas width=20 height=20></canvas>",
        "<video src=x></video>",
        "<iframe src='https://example.com'></iframe>",
    ] {
        let why = refused(body);
        assert!(matches!(why, Unsupported::Element(_)), "{body}: {why}");
    }
    let why = refused("<style>p{writing-mode:vertical-rl}</style><p>x</p>");
    assert_eq!(why, Unsupported::Style("writing-mode"));
    for kind in ["range", "RANGE"] {
        let why = refused(&format!("<input type={kind}>"));
        assert_eq!(why, Unsupported::Element("input type=range".to_owned()));
    }
}

#[test]
fn what_a_script_puts_into_a_page_is_looked_at_too() {
    for part in [
        "<select><option>x</option></select>",
        "<iframe></iframe>",
        "<input type=range>",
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
