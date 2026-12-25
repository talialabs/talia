//! Pages drawn as the server draws them. This test program stands in for `talia`: a shell starts
//! it on [`the_drawing_process`].

#![allow(clippy::unwrap_used, reason = "tests")]

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use talia_kernel::{PagePicture, PageRenderer, PageToDraw};
use talia_pages::{Drawer, Program, child};
use talia_prims::{Clock, ManualClock, SystemClock};

fn program() -> Program {
    let script = r#"TALIA_TEST_CHILD=1 exec "$0" --exact the_drawing_process \
        --nocapture 3>&1 >/dev/null"#;
    let tests = std::env::current_exe().unwrap();
    let args: [OsString; 3] = ["-c".into(), script.into(), tests.into()];
    Program {
        program: "/bin/sh".into(),
        args: args.into(),
    }
}

fn drawer() -> Drawer {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new());
    Drawer::new(move || Arc::clone(&clock), program())
}

/// Not a test: what [`program`] starts.
#[test]
fn the_drawing_process() {
    if std::env::var_os("TALIA_TEST_CHILD").is_none() {
        return;
    }
    let mut output = std::fs::File::options()
        .write(true)
        .open("/dev/fd/3")
        .unwrap();
    let status = child::serve(std::io::stdin(), &mut output);
    std::process::exit(status.into());
}

fn page(body: &str) -> PageToDraw {
    PageToDraw {
        html: format!("<!doctype html><style>html,body{{margin:0}}</style>{body}"),
        fragment: "#t=1".to_owned(),
    }
}

/// The picture's width, height and its colour, all of one.
fn pixels(picture: &PagePicture) -> (u32, u32, Vec<u8>) {
    let png = STANDARD.decode(&picture.png).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut all = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut all).unwrap();
    (frame.width, frame.height, all)
}

fn said(picture: &PagePicture) -> Vec<(&str, &str)> {
    let messages = picture.console.iter();
    messages
        .map(|message| (message.level, message.text.as_str()))
        .collect()
}

/// What upstream's Chromium made of the same pages (`tests/upstream/render.record.ts`): how tall
/// they are, what a picture shows, and how what they say is cut.
#[tokio::test]
async fn pages_are_as_tall_as_in_upstreams_browser() {
    let drawer = drawer();
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/render.json")).unwrap();
    let widths: Vec<u32> = serde_json::from_value(recorded["widths"].clone()).unwrap();
    for case in recorded["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let drawn = PageToDraw {
            html: case["html"].as_str().unwrap().to_owned(),
            fragment: case["fragment"].as_str().unwrap().to_owned(),
        };
        let width = u32::try_from(case["width"].as_u64().unwrap()).unwrap();
        let light = case["light"] == true;
        let picture = drawer.picture(drawn.clone(), width, light).await.unwrap();
        assert_eq!(picture.content_height, case["contentHeight"], "{name}");
        // Upstream's picture of nothing is a row too.
        assert_eq!(picture.captured_height, case["capturedHeight"], "{name}");
        let (wide, high, _) = pixels(&picture);
        assert_eq!((wide, high), (width, picture.captured_height), "{name}");
        let heights = drawer.heights(drawn, &widths).await;
        assert_eq!(serde_json::json!(heights), case["heights"], "{name}");
        if name == "a long line and a long list" {
            let expected = case["consoleMessages"].as_array().unwrap();
            let expected: Vec<_> = expected
                .iter()
                .map(|one| {
                    (
                        one["level"].as_str().unwrap(),
                        one["text"].as_str().unwrap(),
                    )
                })
                .collect();
            assert_eq!(said(&picture), expected);
        }
    }
}

#[tokio::test]
async fn the_viewers_colours_and_letters_are_in_the_picture() {
    let drawer = drawer();
    // {"variables":{"--background":"#102030"}}
    let themed = PageToDraw {
        html: "<!doctype html><style id=\"t3-theme\">:root{--background:#fff}</style>\
               <style>html,body{margin:0;background:var(--background)}</style>\
               <div style='height:40px'></div><p id=p style='margin:0;color:#fff'>MMMM</p>"
            .to_owned(),
        fragment: "#t3-theme=%7B%22variables%22%3A%7B%22--background%22%3A%22%23102030%22%7D%7D"
            .to_owned(),
    };
    let picture = drawer.picture(themed, 300, false).await.unwrap();
    let (width, _, all) = pixels(&picture);
    assert_eq!(all[..4], [0x10, 0x20, 0x30, 0xff]);
    // Letters are there on a machine without any font too.
    let (pixels, _) = all[width as usize * 4 * 40..].as_chunks::<4>();
    assert!(pixels.iter().filter(|pixel| pixel[0] > 200).count() > 50);
}

#[tokio::test]
async fn a_picture_waits_for_what_fades_in_and_tells_what_is_not_there() {
    let drawer = drawer();
    let fading = page(
        "<style>@keyframes in{from{opacity:0}}div{height:20px;background:#ff0000;animation:in .5s}</style>\
         <div></div><video src=x></video><script>console.warn('w'); missing()</script>",
    );
    let picture = drawer.picture(fading, 300, true).await.unwrap();
    assert_eq!(pixels(&picture).2[..4], [0xff, 0, 0, 0xff]);
    let said = said(&picture);
    assert_eq!(said[0], ("warning", "w"));
    assert_eq!(said[1].0, "error");
    assert!(said[1].1.contains("missing is not defined"), "{said:?}");
    let (level, last) = *said.last().unwrap();
    assert_eq!(level, "warning");
    assert!(last.starts_with("Not all of this page can be shown: "));
}

#[tokio::test]
async fn a_page_gets_nothing_of_this_machine() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let home = tempfile::tempdir().unwrap();
    let secret = home.path().join("secret.txt");
    std::fs::write(&secret, "the-servers-own-words").unwrap();
    let secret = format!("file://{}", secret.display());
    let tried = page(&format!(
        "<img src='{at}/a'><img src='{secret}'><link rel=stylesheet href='{at}/b'>\
         <script src='{at}/c'></script><iframe src='{secret}'></iframe>\
         <script>for (const url of ['{at}/d', '{secret}'])
           fetch(url).then((r) => r.text()).then((t) => console.log('got ' + t), () => console.log('refused'))
         </script>"
    ));
    let picture = drawer().picture(tried, 728, false).await.unwrap();
    let refused = said(&picture)
        .iter()
        .filter(|one| one.1 == "refused")
        .count();
    assert_eq!(refused, 2, "{:?}", said(&picture));
    let all = format!("{:?}", picture.console);
    assert!(!all.contains("the-servers-own-words"), "{all}");
    assert!(listener.accept().is_err());
}

/// Waits, without sleeping, until `done` says so.
async fn until(mut done: impl FnMut() -> bool) {
    while !done() {
        tokio::task::yield_now().await;
    }
}

/// The processes this test program started that are not over.
#[cfg(target_os = "linux")]
fn drawing() -> usize {
    let own = std::process::id().to_string();
    let entries = std::fs::read_dir("/proc").unwrap().flatten();
    entries
        .filter(|entry| {
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            let after = stat.rsplit(") ").next().unwrap_or_default();
            let mut words = after.split(' ');
            !matches!(words.next(), Some("Z" | "X")) && words.next() == Some(&own)
        })
        .count()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_drawing_that_is_late_or_given_up_is_killed() {
    // As nextest runs it, alone in its process.
    if std::env::var_os("NEXTEST").is_none() {
        return;
    }
    let clock = Arc::new(ManualClock::default());
    let own: Arc<dyn Clock> = clock.clone();
    // One that never reads the page.
    let stuck = Program {
        program: "/bin/sleep".into(),
        args: vec!["1000".into()],
    };
    let drawer = Drawer::new(move || Arc::clone(&own), stuck);
    let ((), refused) = tokio::join!(
        async {
            until(|| drawing() == 1).await;
            clock.advance(Duration::from_secs(21)).await;
        },
        drawer.picture(page("late"), 300, false)
    );
    let why = "The page could not be drawn: it did not finish within 20 seconds.";
    assert_eq!(refused.unwrap_err().to_string(), why);
    until(|| drawing() == 0).await;
    let ((), heights) = tokio::join!(
        async {
            until(|| drawing() == 1).await;
            clock.advance(Duration::from_secs(7)).await;
        },
        drawer.heights(page("late"), &[300])
    );
    assert_eq!(heights, None);
    until(|| drawing() == 0).await;
    {
        let mut waiting = std::pin::pin!(drawer.picture(page("left"), 300, false));
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("it ended"),
            () = until(|| drawing() == 1) => {}
        }
    }
    until(|| drawing() == 0).await;
    let ((), refused) = tokio::join!(
        async {
            until(|| drawing() == 1).await;
            drawer.stop();
        },
        drawer.picture(page("stopped"), 300, false)
    );
    let why = "The page could not be drawn: the server is stopping.";
    assert_eq!(refused.unwrap_err().to_string(), why);
    until(|| drawing() == 0).await;
}

#[tokio::test]
async fn a_hostile_page_ends_its_process_and_no_more() {
    // An unoptimised program takes long to count a loop's rounds: the limits of the child's hold.
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::default());
    let drawer = Drawer::new(move || Arc::clone(&clock), program());
    // What a script asks without end is stopped, and the rest of the page is there.
    let endless = page("<div style='height:70px'></div><script>for (;;) {}</script>");
    assert_eq!(drawer.heights(endless, &[300]).await, Some(vec![(300, 70)]));
    let flood =
        page("<script>const all = []; for (;;) all.push('x'.repeat(1e8) + all.length)</script>");
    let _ = drawer.picture(flood, 300, false).await;
    let next = drawer.heights(page("<div style='height:9px'></div>"), &[300]);
    assert_eq!(next.await, Some(vec![(300, 9)]));
}
