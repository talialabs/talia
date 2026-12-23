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
    ("file-tasks", |app| tasks(app, false)),
    ("file-tasks-dark", |app| tasks(app, true)),
    ("file-table", |app| table(app, false, TABLE)),
    ("file-table-dark", |app| table(app, true, TABLE)),
    ("file-table-wide", |app| table(app, false, &wide())),
    ("file-table-empty", |app| table(app, false, "")),
    ("file-conflict", |app| conflict(app, false)),
    ("file-conflict-dark", |app| conflict(app, true)),
];

const TASKS: &str = "# Before the move\n\n- [x] count the lamps\n- [ ] order **wicks**\n\
  - [ ] ask for the long ones\n- [ ] label the box\n";

const TABLE: &str = "part,count,price,since\nlens,1,12.50,2024-01-05\nwick,24,0.20,2024-02-11\n\
\"oil, lamp\",3,4.00,2024-03-30\nglass,2,\"1,200.00\",2024-04-02\n";

/// Forty columns, a hundred rows.
fn wide() -> String {
    let record = |row: usize| {
        let cells: Vec<String> = (0..40).map(|column| format!("{}", row * column)).collect();
        cells.join(",") + "\n"
    };
    (0..=100).map(record).collect()
}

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

/// Opens the panel's tab of a file that says `contents`.
fn file(app: &mut App, dark: bool, path: &str, contents: &str) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_surface(Surface::File(path.to_owned()));
        answer(
            main,
            "projects.readFile",
            serde_json::json!({
                "relativePath": path, "contents": contents,
                "byteLength": contents.len(), "truncated": false,
            }),
        );
    }
}

fn markdown(app: &mut App, dark: bool) {
    let path = "docs/lamp.md";
    file(app, dark, path, NOTES);
    if let Some(main) = app.main_mut() {
        main.set_rendered(path, true);
    }
}

fn tasks(app: &mut App, dark: bool) {
    let path = "docs/move.md";
    file(app, dark, path, TASKS);
    if let Some(main) = app.main_mut() {
        main.set_rendered(path, true);
    }
}

/// Something typed, and a file that an agent wrote meanwhile.
fn conflict(app: &mut App, dark: bool) {
    let path = "docs/lamp.txt";
    let read = "Lamp notes\n\nThe lamp blinks twice.\nTrim the wick on Friday.\n";
    file(app, dark, path, read);
    if let Some(main) = app.main_mut() {
        if let Some(edit) = main.file_editor_mut(path) {
            edit.text = edit.text.replace("twice", "three times");
        }
        main.write_file_now(path);
        let theirs = read.replace("on Friday", "every day") + "Order more oil.\n";
        answer(
            main,
            "projects.readFile",
            serde_json::json!({
                "relativePath": path, "contents": theirs,
                "byteLength": theirs.len(), "truncated": false,
            }),
        );
    }
}

fn table(app: &mut App, dark: bool, contents: &str) {
    file(app, dark, "parts.csv", contents);
}
