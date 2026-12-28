//! Made-up data for the pictures of a thread: one that an answer names and a tool answered with,
//! and one of them opened over the window.

use std::sync::Arc;

use rune::Phase;
use serde_json::json;
use talia_native_client::attached::{File, Source};
use talia_native_client::send::Picture;
use talia_native_client::thread::{Kind, RunStatus, Status, ToolKind};
use talia_native_client::{Action, Event, Refusal};

use crate::app::viewer::Origin;
use crate::app::{App, Main, Server};
use crate::draw::Tool;
use crate::scenes::{Scene, answer, item, show, thread_of, tool, user};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("answer-players", |app| playing(app, false)),
    ("answer-players-dark", |app| playing(app, true)),
    ("answer-pictures", |app| answered(app, false)),
    ("answer-pictures-dark", |app| answered(app, true)),
    ("table-pictures", |app| saying(app, false, LINED)),
    ("table-pictures-dark", |app| saying(app, true, LINED)),
    ("gone-pictures", |app| saying(app, false, GONE)),
    ("gone-pictures-dark", |app| saying(app, true, GONE)),
    ("tool-pictures", |app| looked(app, false)),
    ("tool-pictures-dark", |app| looked(app, true)),
    ("drawing", |app| drawn(app, false)),
    ("drawing-dark", |app| drawn(app, true)),
    ("viewed-strip", |app| stripped(app, false)),
    ("viewed-strip-dark", |app| stripped(app, true)),
    ("side-pictures", |app| aside(app, false)),
    ("side-pictures-dark", |app| aside(app, true)),
    ("viewer", |app| opened(app, false)),
    ("viewer-dark", |app| opened(app, true)),
    ("viewer-wide", |app| own(app, false, (1200, 200))),
    ("viewer-wide-dark", |app| own(app, true, (1200, 200))),
    ("viewer-tall", |app| own(app, false, (200, 2000))),
    ("viewer-large", |app| own(app, false, (2000, 1500))),
];

const SAID: &str = "I drew both curves. The new one starts sooner:\n\n\
![The two curves](charts/curves.png)\n\n\
The harbour, from the quay:\n\n![The harbour](https://pictures.invalid/harbour.png)\n\n\
And the run as it was recorded: ![run](charts/run.mp4)";

const PLAYED: &str = "First the horn, as it was recorded:\n\n\
![The horn](media/horn.mp3)\n\nThen the run of the lamp:\n\n![The run](charts/run.mp4)\n\n\
And from the quay:\n\n- in the morning ![The quay](charts/quay.mp4)\n- nothing at night\n\n\
Both start sooner now.";

/// Pictures in the cells of a table, in lists and in lines of text; one of them is not to be had.
const LINED: &str = "Before and after, side by side:\n\n\
| Page | Before | After |\n|---|---|---|\n\
| Curves | ![The old curves](/work/lighthouse/charts/before.png) | ![The new curves](charts/curves.png) |\n\
| Harbour | ![The harbour](https://pictures.invalid/harbour.png) | ![The lost one](charts/gone.png) |\n\n\
The sign ![lamp](signs/lamp.png) stands for a lamp that is lit.\n\n\
- ![lamp](signs/lamp.png) the north lamp\n- the harbour from the quay: ![The quay](charts/quay.png)\n";

/// Two pictures of one paragraph, and pictures whose files are gone: alone, two in one paragraph,
/// among words, in a list and in a table.
const GONE: &str = "Both pages:\n\n\
![The old curves](charts/before.png) ![The new curves](charts/quay.png)\n\n\
The harbour is gone:\n\n![The harbour from the quay](old/gone.png)\n\n\
So are these two:\n\n![Left](left/gone.png)\n![Right, with a caption that is much longer than \
the box it stands in and has to go on in a second line and a third one](right/gone.png)\n\n\
In the middle of words ![a lamp](lamp/gone.png) nothing runs over anything.\n\n\
- first ![the first](first/gone.png)\n- second\n\n\
| Before | After |\n|---|---|\n| ![The old page](page/gone.png) | none |\n";

/// An answer of these words, with what it names.
pub fn saying(app: &mut App, dark: bool, words: &str) {
    let items = vec![
        user("ask", "r1", "Show me the pages before and after."),
        answer("said", "r1", words),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut() {
        main.want_answer_media("said");
        serve(main);
    }
}

/// An answer that is still being said, with a sound and two videos among its words.
fn playing(app: &mut App, dark: bool) {
    let said = Kind::Assistant {
        text: PLAYED.into(),
        streaming: true,
    };
    let items = vec![
        user("ask", "r1", "Record the horn and the lamp."),
        item("said", "r1", Status::Running, said),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
}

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
    match path.rsplit('/').next().unwrap_or_default() {
        "curves.png" => picture(640, 360, 0),
        "harbour.png" => picture(400, 300, 1),
        "lamp.png" => picture(16, 16, 1),
        _ => picture(320, 320, 2),
    }
}

/// Where the system's player would have the file at `path` from.
fn played(path: &str) -> Arc<[u8]> {
    let name = path.rsplit('/').next().unwrap_or_default();
    let played = json!({"address": format!("http://127.0.0.1:1/made-up/{name}"), "size": 90_000});
    played.to_string().into_bytes().into()
}

/// Answers what was asked of the server, and what that asks in turn, with invented pictures.
pub fn serve(main: &mut Main) {
    serve_at(main, "first");
}

/// The same, where `revision` is what the server says of the files' state.
pub fn serve_at(main: &mut Main, revision: &str) {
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
                    // The server writes a name as an address has it.
                    let written = name.replace('%', "%25").replace(' ', "%20");
                    if name == "gone.png" {
                        let refusal = Refusal {
                            tag: String::new(),
                            text: "No such file.".into(),
                        };
                        main.heard(Event::Answered {
                            number,
                            answer: Err(refusal),
                        });
                        continue;
                    }
                    main.heard(Event::Answered {
                        number,
                        answer: Ok(json!({
                            "relativeUrl": format!("/api/assets/t/{written}"),
                            "fileRevision": revision,
                        })),
                    });
                }
                Action::Fetch {
                    number,
                    source,
                    decode,
                } => {
                    let bytes: Arc<[u8]> = match source {
                        Source::File(bytes) => bytes,
                        Source::Path(path) | Source::Sized { path, .. } => named(&path).into(),
                        Source::Played { path, .. }
                        | Source::App(path)
                        | Source::Shown { path, .. } => played(&path),
                        Source::Own(_) | Source::Reach | Source::AgentIcon(_) => continue,
                        Source::Web(_) => named("/harbour.png").into(),
                        Source::Media { kind: true, .. } => b"image/png".as_slice().into(),
                        Source::Media {
                            address,
                            served: true,
                            ..
                        } => named(&address).into(),
                        Source::Media { .. } => named("/harbour.png").into(),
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
        // The line of what the turn does right now, and the step in it.
        main.toggle("group:shot");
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

/// Steps of a turn under way that looked at pictures: the line of them, and the pictures under it.
fn stripped(app: &mut App, dark: bool) {
    let read = |id: &str, path: &str, status: Status| {
        let mut looked = tool(ToolKind::Other, "Read", path);
        looked.viewed = Some(path.to_owned());
        item(id, "r1", status, Kind::Tool(looked))
    };
    let items = vec![
        user("ask", "r1", "Compare the two curves."),
        read("before", "charts/before.png", Status::Done),
        read("after", "charts/curves.png", Status::Done),
        read("again", "charts/curves.png", Status::Done),
        read("coming", "charts/next.png", Status::Running),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    if let Some(main) = app.main_mut() {
        // What the strip asks for: a picture two steps looked at is there once.
        let mut ended = main.gallery();
        ended.dedup_by(|next, kept| next.name == kept.name);
        main.want_pictures(None, &ended);
        serve(main);
    }
}

/// A side chat beside its thread, whose answer names a picture and whose step looked at one.
fn aside(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Draw the old and the new curve."),
        answer("told", "r1", "Both are drawn."),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut looked = tool(ToolKind::Other, "Read", "charts/before.png");
    looked.viewed = Some("charts/before.png".to_owned());
    let items = vec![
        user("why", "s1", "Show me the difference."),
        item("seen", "s1", Status::Done, Kind::Tool(looked)),
        answer(
            "shown",
            "s1",
            "Here:\n\n![The two curves](charts/curves.png)",
        ),
    ];
    let mut side = thread_of(items, &[("s1", RunStatus::Completed)]);
    side.id = "aside".into();
    // The server's list has it, with the folder its paths are told from.
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    if let Some(row) = shell.threads.iter().find(|row| row.id == "t1") {
        let mut listed = (**row).clone();
        listed.id = "aside".to_owned();
        shell.threads.push(Arc::new(listed));
    }
    view.shell = Arc::new(shell);
    main.show_at_once(view);
    main.open_side_chat("aside");
    main.hold_side_view("aside", side);
    main.want_tool_media_of(Some("aside"), "seen");
    main.want_answer_media_of(Some("aside"), "shown");
    main.toggle("seen");
    serve(main);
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

/// A picture of the message being written, opened over the window.
fn own(app: &mut App, dark: bool, (width, height): (u32, u32)) {
    answered(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let picture = Picture::new("own.png", picture(width, height, 2));
    main.attach(picture.unwrap_or_else(|| unreachable!("a PNG")));
    let thread = main.thread_id().map(str::to_owned).unwrap_or_default();
    main.open_draft_picture(&thread, 0);
    serve(main);
}

/// A picture of the message being written, drawn on.
fn drawn(app: &mut App, dark: bool) {
    answered(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let picture = Picture::new("harbour.png", picture(640, 360, 1));
    main.attach(picture.unwrap_or_else(|| unreachable!("a PNG")));
    let thread = main.thread_id().map(str::to_owned).unwrap_or_default();
    main.open_draft_picture(&thread, 0);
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
