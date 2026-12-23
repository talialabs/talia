//! Made-up pages an agent showed, for pictures and tests.

use serde_json::json;
use talia_native_client::html;
use talia_native_client::thread::RunStatus;
use talia_native_client::thread::{Kind, Status};

use crate::app::App;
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
