//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: made-up data for its pictures.

use talia_native_client::{Action, Event};

use crate::app::right::Surface;
use crate::app::{App, Main, Server};
use crate::scenes::{Scene, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("file-picture", |app| picture(app, false)),
    ("file-picture-dark", |app| picture(app, true)),
    ("file-markdown", |app| markdown(app, false)),
    ("file-markdown-dark", |app| markdown(app, true)),
];

const NOTES: &str = "# Lamp notes\n\nThe lamp **blinks** when the line is down.\n\n\
## Parts\n\n- a lens\n- a wick\n\n| part | count |\n|---|---:|\n| lens | 1 |\n| wick | 2 |\n\n\
```rust\nfn light() -> bool {\n    true\n}\n```\n";

/// A board of squares, 640 by 400.
fn board() -> Vec<u8> {
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 400;
    let mut pixels = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let dark = (x / 40 + y / 40) % 2 == 0;
            let shade = u8::try_from(x * 255 / WIDTH).unwrap_or(u8::MAX);
            let other = u8::try_from(y * 255 / HEIGHT).unwrap_or(u8::MAX);
            let ink = if dark {
                [shade, 90, other]
            } else {
                [240, 240, 240]
            };
            pixels.extend_from_slice(&ink);
        }
    }
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgb);
    let written = encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&pixels));
    if written.is_err() {
        file.clear();
    }
    file
}

/// Answers the last request of `method` as the server would.
fn answer(main: &mut Main, method: &str, value: serde_json::Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

fn picture(app: &mut App, dark: bool) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        let path = "shots/lantern.png";
        main.open_surface(Surface::File(path.to_owned()));
        main.keep_file_picture_of(path, &board());
    }
}

fn markdown(app: &mut App, dark: bool) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        let path = "docs/lamp.md";
        main.open_surface(Surface::File(path.to_owned()));
        answer(
            main,
            "projects.readFile",
            serde_json::json!({
                "relativePath": path, "contents": NOTES,
                "byteLength": NOTES.len(), "truncated": false,
            }),
        );
        main.set_markdown_rendered(path, true);
    }
}
