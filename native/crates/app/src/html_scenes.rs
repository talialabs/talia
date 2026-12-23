//! Made-up pages an agent showed, for pictures and tests.

use serde_json::json;
use talia_native_client::attached::Decoded;
use talia_native_client::html;
use talia_native_client::thread::RunStatus;
use talia_native_client::thread::{Kind, Status};

use crate::app::App;
use crate::app::html::Size;
use crate::scenes;

pub const ATTACHMENT: &str = "scene-0f8fad5b-d9cb-469f-a165-70867728950e-html";

fn shown() -> html::Page {
    let output = json!({"htmlRender": {"attachmentId": ATTACHMENT, "title": "Lamp hours",
        "height": 260}});
    html::of("html_render", &output, "completed", "scene").unwrap_or_else(|| {
        unreachable!("the output above is a render");
    })
}

/// A conversation with a page in it, whose picture is asked for and not there yet.
pub fn page(app: &mut App, dark: bool) {
    let items = vec![
        scenes::user("ask", "r1", "How long was each lamp on this week?"),
        scenes::answer("lead", "r1", "Here are the hours by lamp:"),
        scenes::item("page", "r1", Status::Done, Kind::Page(Box::new(shown()))),
        scenes::answer("after", "r1", "The hall lamp was on the longest."),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, dark, thread);
}

/// Bars on the theme's background, as the server's picture of a chart would be.
fn bars(width: u32, height: u32, dark: bool) -> Decoded {
    let (paper, ink) = if dark {
        ([22, 22, 24, 255], [45, 212, 191, 255])
    } else {
        ([255, 255, 255, 255], [13, 148, 136, 255])
    };
    let hours = [90, 55, 70, 30, 45];
    let pixels = (0..height).flat_map(|y| {
        (0..width).flat_map(move |x| {
            let bar = usize::try_from(x * 5 / width).unwrap_or(0);
            let within = x % (width / 5);
            let top = height - height * hours[bar.min(4)] / 100;
            let filled = y >= top && within > width / 40 && within < width / 6;
            if filled { ink } else { paper }
        })
    });
    Decoded {
        natural: (width, height),
        size: (width, height),
        rgba: pixels.collect(),
    }
}

/// The picture arrives, as wide as the server was asked for.
pub fn arrive(app: &mut App, large: bool, dark: bool, width: u32) {
    let page = shown();
    let size = Size {
        width,
        scale: 1,
        dark,
        background: 0,
    };
    if let Some(main) = app.main_mut() {
        main.keep_page_file(&page, large, size, bars(width, 260 * width / 720, dark));
    }
}
