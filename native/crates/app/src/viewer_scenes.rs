//! Made-up data for the pictures of a thread: one that an answer names and a tool answered with,
//! and one of them opened over the window.

use std::sync::Arc;

use rune::Phase;
use serde_json::json;
use talia_native_client::attached::{File, Source};
use talia_native_client::send::Picture;
use talia_native_client::thread::{Kind, RunStatus, Status, ToolKind};
use talia_native_client::{Action, Event};

use crate::app::viewer::Origin;
use crate::app::{App, Main, Server};
use crate::draw::Tool;
use crate::scenes::{Scene, answer, item, show, thread_of, tool, user};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("answer-pictures", |app| answered(app, false)),
    ("answer-pictures-dark", |app| answered(app, true)),
    ("tool-pictures", |app| looked(app, false)),
    ("tool-pictures-dark", |app| looked(app, true)),
    ("drawing", |app| drawn(app, false)),
    ("drawing-dark", |app| drawn(app, true)),
    ("viewer", |app| opened(app, false)),
    ("viewer-dark", |app| opened(app, true)),
];

const SAID: &str = "I drew both curves. The new one starts sooner:\n\n\
![The two curves](charts/curves.png)\n\n\
The harbour, from the quay:\n\n![The harbour](https://pictures.invalid/harbour.png)\n\n\
And the run as it was recorded: ![run](charts/run.mp4)";

/// Stripes of one hue, so that no two pictures look alike.
fn picture(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let hue = [
        [90, 130, 180],
        [190, 130, 90],
        [90, 160, 120],
        [140, 110, 170],
    ];
    let [red, green, blue] = hue[(seed % 4) as usize];
    let rgba: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x + y) / 40 % 2 == 0))
        .flat_map(|light| {
            let add = if light { 50 } else { 0 };
            [red + add, green + add, blue + add, 255]
        })
        .collect();
    rune::image::encode_png_rgba8(width, height, &rgba).unwrap_or_default()
}

fn named(path: &str) -> Vec<u8> {
    match path {
        "/curves.png" => picture(640, 360, 0),
        "/harbour.png" => picture(400, 300, 1),
        _ => picture(320, 320, 2),
    }
}

/// Answers what was asked of the server, and what that asks in turn, with invented pictures.
pub fn serve(main: &mut Main) {
    let mut done = 0;
    loop {
        let Server::Scripted(actions) = &main.server else {
            return;
        };
        let new: Vec<Action> = actions[done.min(actions.len())..].to_vec();
        if new.is_empty() {
            return;
        }
        done = actions.len();
        for action in new {
            match action {
                Action::Call { number, call } if call.method == "assets.createUrl" => {
                    let resource = &call.payload["resource"];
                    let name = (resource["path"].as_str())
                        .and_then(|path| path.rsplit('/').next())
                        .unwrap_or("output.png");
                    main.heard(Event::Answered {
                        number,
                        answer: Ok(json!({ "relativeUrl": format!("/{name}") })),
                    });
                }
                Action::Fetch {
                    number,
                    source,
                    decode,
                } => {
                    let bytes: Arc<[u8]> = match source {
                        Source::File(bytes) => bytes,
                        Source::Path(path) => named(&path).into(),
                        Source::Own(_) => continue,
                        Source::Web(_) => named("/harbour.png").into(),
                    };
                    let decoded = decode(&bytes);
                    main.heard(Event::Fetched {
                        number,
                        file: Ok(File { bytes, decoded }),
                    });
                }
                _ => {}
            }
        }
    }
}

fn screenshot() -> Kind {
    let mut looked = tool(ToolKind::Other, "screenshot", "the harbour page");
    looked.pictures = 2;
    Kind::Tool(looked)
}

/// A tool's row, open, with the two pictures it answered with.
fn looked(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Look at the harbour page."),
        item("shot", "r1", Status::Done, screenshot()),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    if let Some(main) = app.main_mut() {
        main.toggle("shot");
        main.want_tool_media("shot");
        serve(main);
    }
}

fn answered(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Draw the old and the new curve."),
        item("shot", "r1", Status::Done, screenshot()),
        answer("said", "r1", SAID),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut() {
        main.want_answer_media("said");
        serve(main);
    }
}

fn opened(app: &mut App, dark: bool) {
    answered(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_picture(&Origin::Named {
            item: "said".to_owned(),
            source: "charts/curves.png".to_owned(),
        });
        serve(main);
    }
}

/// A picture of the message being written, drawn on.
fn drawn(app: &mut App, dark: bool) {
    answered(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let picture = Picture::new("harbour.png", picture(640, 360, 1));
    main.attach(picture.unwrap_or_else(|| unreachable!("a PNG")));
    main.open_draft_picture(0);
    serve(main);
    main.start_drawing();
    main.drawing_area(1200.0, 640.0);
    let theme = [0x25, 0x63, 0xeb];
    let drag = |main: &mut Main, from: [f32; 2], to: [f32; 2]| {
        main.draw_pointer(Phase::Down, from, 1.0, theme);
        main.draw_pointer(Phase::Move, [(from[0] + to[0]) / 2.0, from[1]], 1.0, theme);
        main.draw_pointer(Phase::Up, to, 1.0, theme);
    };
    main.drawing_color(1);
    drag(main, [80.0, 80.0], [240.0, 160.0]);
    main.drawing_tool(Tool::Arrow);
    drag(main, [200.0, 280.0], [420.0, 180.0]);
    main.drawing_tool(Tool::Text);
    main.draw_pointer(Phase::Down, [430.0, 130.0], 1.0, theme);
    if let Some(input) = main.label_input() {
        input.insert("this one");
    }
    main.finish_label();
}
