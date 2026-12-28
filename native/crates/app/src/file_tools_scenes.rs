//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: made-up data for its pictures.

use base64::Engine as _;
use rune_text_fonts::fonts::default_fonts::native_inter_bytes;
use serde_json::json;
use talia_native_client::attached::File;
use talia_native_client::{Action, Event, Refusal};

use crate::app::right::Surface;
use crate::app::{App, Main, Server};
use crate::browser_settings_scenes::without_sandbox;
use crate::scenes::{Scene, tools};
use crate::sheets_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("file-picture", |app| picture(app, false)),
    ("file-picture-dark", |app| picture(app, true)),
    ("file-database", |app| database(app, false, Sample::Whole)),
    ("file-database-dark", |app| {
        database(app, true, Sample::Whole)
    }),
    ("file-database-wal", |app| {
        database(app, false, Sample::Logged)
    }),
    ("file-database-damaged", |app| {
        database(app, false, Sample::Broken)
    }),
    ("file-database-large", |app| {
        database(app, false, Sample::Large)
    }),
    ("file-database-attachment", |app| {
        database(app, false, Sample::Attached)
    }),
    ("file-workbook", |app| workbook(app, false, Sample::Whole)),
    ("file-workbook-dark", |app| {
        workbook(app, true, Sample::Whole)
    }),
    ("file-workbook-locked", |app| {
        workbook(app, false, Sample::Broken)
    }),
    ("file-workbook-large", |app| {
        workbook(app, false, Sample::Large)
    }),
    ("file-workbook-attachment", |app| {
        workbook(app, false, Sample::Attached)
    }),
    ("file-archive", |app| archive(app, false, None)),
    ("file-archive-dark", |app| archive(app, true, None)),
    ("file-archive-text", |app| {
        archive(app, false, Some("notes/tides.txt"));
    }),
    ("file-archive-picture", |app| {
        archive(app, false, Some("lamp.png"))
    }),
    ("file-archive-attachment", |app| {
        attached_archive(app, false);
    }),
    ("file-archive-attachment-dark", |app| {
        attached_archive(app, true);
    }),
    ("file-book", |app| book(app, false, Volume::Whole)),
    ("file-book-dark", |app| book(app, true, Volume::Whole)),
    ("file-book-attachment", |app| {
        book(app, false, Volume::Attached)
    }),
    ("file-book-attachment-dark", |app| {
        book(app, true, Volume::Attached)
    }),
    ("file-book-damaged", |app| book(app, false, Volume::Broken)),
    ("file-book-large", |app| book(app, false, Volume::Large)),
    ("file-font", |app| font(app, false, true, false)),
    ("file-font-dark", |app| font(app, true, true, false)),
    ("file-font-damaged", |app| font(app, false, false, false)),
    ("file-font-attachment", |app| font(app, false, true, true)),
    ("file-font-attachment-dark", |app| {
        font(app, true, true, true)
    }),
    ("file-binary", |app| binary(app, false)),
    ("file-binary-dark", |app| binary(app, true)),
    ("file-markdown", |app| markdown(app, false)),
    ("file-markdown-dark", |app| markdown(app, true)),
    ("file-tasks", |app| tasks(app, false)),
    ("file-tasks-dark", |app| tasks(app, true)),
    ("file-large", |app| large(app, false, &horns(12))),
    ("file-large-dark", |app| large(app, true, &horns(12))),
    // One line longer than is listed.
    ("file-large-line", |app| {
        large(app, false, &"x".repeat(1_100_000))
    }),
    ("file-large-broken", large_broken),
    ("file-notebook", |app| notebook(app, false, &tides())),
    ("file-notebook-dark", |app| notebook(app, true, &tides())),
    ("file-table", |app| table(app, false, TABLE)),
    ("file-table-dark", |app| table(app, true, TABLE)),
    ("file-table-wide", |app| table(app, false, &wide())),
    ("file-table-empty", |app| table(app, false, "")),
    ("file-page", |app| page(app, false, Drawn::Page)),
    ("file-page-dark", |app| page(app, true, Drawn::Page)),
    ("file-page-failed", |app| page(app, false, Drawn::Refused)),
    ("file-page-no-sandbox", |app| boxless(app, false)),
    ("file-page-no-sandbox-dark", |app| boxless(app, true)),
    ("file-page-source", |app| page(app, false, Drawn::Source)),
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

/// The number of the last request of `method`.
fn asked(main: &Main, method: &str) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    })
}

/// Answers the last request of `method` as the server would.
fn answer(main: &mut Main, method: &str, value: serde_json::Value) {
    if let Some(number) = asked(main, method) {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

/// The file that was asked for last says this.
fn fetched(main: &mut Main, text: &str) {
    fetched_bytes(main, text.as_bytes());
}

fn fetched_bytes(main: &mut Main, bytes: &[u8]) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let file = Ok(File {
            bytes: bytes.into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    }
}

const PAGE_PATH: &str = "site/index.html";
const PAGE_SOURCE: &str = "<!doctype html>\n<title>Lamp notes</title>\n<h1>Lamp notes</h1>\n\
<p>Trim the wick on Friday.</p>\n";

/// What became of the page of an HTML file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawn {
    Page,
    Refused,
    Source,
}

/// The page on a computer whose web engine has no sandbox for it.
fn boxless(app: &mut App, dark: bool) {
    page(app, dark, Drawn::Page);
    if let Some(main) = app.main_mut() {
        main.set_web_engine(Some(without_sandbox()), None);
        if dark {
            main.toggle_tells_page();
        }
    }
}

/// The tab of an HTML file.
fn page(app: &mut App, dark: bool, drawn: Drawn) {
    tools(app, dark);
    let draws = app.draws_pages();
    let Some(main) = app.main_mut() else { return };
    if draws {
        main.draw_pages_here();
    }
    open(main, PAGE_PATH, PAGE_SOURCE);
    main.sync_file_page();
    if drawn == Drawn::Refused {
        refuse(main, "assets.createUrl", "The file is not there any more.");
        return;
    }
    let address = json!({"relativeUrl": "/api/assets/made-up/index.html"});
    answer(main, "assets.createUrl", address);
    fetched(main, PAGE_SOURCE);
    if drawn == Drawn::Source {
        main.set_rendered(PAGE_PATH, false);
    }
}

fn refuse(main: &mut Main, method: &str, why: &str) {
    if let Some(number) = asked(main, method) {
        let refusal = Refusal {
            tag: "AssetWorkspaceAssetNotFoundError".to_owned(),
            text: why.to_owned(),
        };
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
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

/// A made-up zip: a folder with a text, a picture, words and bytes that are neither.
const HARBOUR: &str = "UEsDBBQAAAAAAABgZFwAAAAAAAAAAAAAAAAGAAAAbm90ZXMvUEsDBBQAAAAIAABgZFxhPSA2lwAAAFgHAAAPAAAAbm90ZXMvdGlkZXMudHh0ldG7DcJAEEXRnCqmAGTNvDG/jFZWsMaWsIzsRUD31HDzkx13Dxunx2if0upqpdmwvNe9beW3WZvu9Vq/ZX49a3db5p27i/FkvGf8wPiR8RPjZ8YviIczzlaDrQZbDbYabDXYarDVYKvBVsVWxVbFVsVWxVbFVsVWxVbFVsVWk60mW022mmw12Wqy1WSryVaTrSZb7cnqH1BLAwQUAAAAAAAAYGRcXpF3AOAAAADgAAAACAAAAGxhbXAucG5niVBORw0KGgoAAAANSUhEUgAAAKAAAAA8CAIAAABuCSZCAAAAp0lEQVR4nO3RAQkAIBDAwM9lNXPaxxQijIMLMNisfQib7wU8ZXCcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEXlmu6WAvsmAUAAAAASUVORK5CYIJQSwMEFAAAAAgAAGBkXMIG6qkkAAAAIgAAAAkAAAByZWFkbWUubWRTVvBILErKLy3i4grJSFXIScwtUEjKyczLLlYoKc9MTtXjAgBQSwMEFAAAAAgAAGBkXFQX5GIGAAAABAAAAAgAAABsYW1wLmJpbmP4/48RAFBLAQIUAxQAAAAAAABgZFwAAAAAAAAAAAAAAAAGAAAAAAAAAAAAAACAAQAAAABub3Rlcy9QSwECFAMUAAAACAAAYGRcYT0gNpcAAABYBwAADwAAAAAAAAAAAAAAgAEkAAAAbm90ZXMvdGlkZXMudHh0UEsBAhQDFAAAAAAAAGBkXF6RdwDgAAAA4AAAAAgAAAAAAAAAAAAAAIAB6AAAAGxhbXAucG5nUEsBAhQDFAAAAAgAAGBkXMIG6qkkAAAAIgAAAAkAAAAAAAAAAAAAAIAB7gEAAHJlYWRtZS5tZFBLAQIUAxQAAAAIAABgZFxUF+RiBgAAAAQAAAAIAAAAAAAAAAAAAACAATkCAABsYW1wLmJpblBLBQYAAAAABQAFABQBAABlAgAAAAA=";

/// The tab of an archive, at its top or at the file `open` of it.
fn archive(app: &mut App, dark: bool, open: Option<&str>) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    let path = "data/harbour.zip";
    main.open_surface(Surface::File(path.to_owned()));
    let key = main.key_of(path).unwrap_or_default();
    let url = json!({"relativeUrl": "/api/assets/token/harbour.zip", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    let bytes = base64::engine::general_purpose::STANDARD.decode(HARBOUR);
    fetched_bytes(main, &bytes.unwrap_or_default());
    let Some(open) = open else { return };
    // Its place in the zip, as it was made.
    let index = [
        "notes",
        "notes/tides.txt",
        "lamp.png",
        "readme.md",
        "lamp.bin",
    ]
    .iter()
    .position(|one| *one == open);
    if let Some((folder, _)) = open.rsplit_once('/') {
        main.open_archive_folder(&key, format!("{folder}/"));
    }
    if let Some(index) = index {
        main.open_archive_member(&key, index, open.to_owned());
    }
}

/// The same archive as a file of a message.
fn attached_archive(app: &mut App, dark: bool) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    main.open_attachment("sent-harbour", "harbour.zip");
    let url = json!({"relativeUrl": "/api/assets/token/harbour.zip", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    let bytes = base64::engine::general_purpose::STANDARD.decode(HARBOUR);
    fetched_bytes(main, &bytes.unwrap_or_default());
}

/// A made-up book (`tests/data/harbour_book.py`): a chapter with a picture, a long one, and a note.
const BOOK: &[u8] = include_bytes!("../tests/data/harbour.epub");

/// What the book of a scene is.
#[derive(Clone, Copy, PartialEq)]
enum Volume {
    Whole,
    Broken,
    /// Longer than is read unasked.
    Large,
    /// A file of a message.
    Attached,
}

/// The tab of a book.
fn book(app: &mut App, dark: bool, volume: Volume) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let draws = app.draws_pages();
    let Some(main) = app.main_mut() else { return };
    if draws {
        main.draw_pages_here();
    }
    if volume == Volume::Attached {
        main.open_attachment("sent-lamp", "harbour-lamp.epub");
    } else {
        main.open_surface(Surface::File("books/harbour-lamp.epub".to_owned()));
    }
    let url = json!({"relativeUrl": "/api/assets/token/harbour-lamp.epub", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    match volume {
        Volume::Whole | Volume::Attached => fetched_bytes(main, BOOK),
        Volume::Broken => fetched_bytes(main, b"Not a book."),
        Volume::Large => too_long(main),
    }
}

/// A made-up database: sixty readings, and a second table of two stations.
const TIDE_LOG: &str = "U1FMaXRlIGZvcm1hdCAzAAIAAQEAQCAgAAAAAgAAAAcAAAAAAAAAAAAAAAIAAAAEAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAC52iQ0AAAACATYAAYQBNgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEwCBhcdHQFtdGFibGVzdGF0aW9uc3N0YXRpb25zB0NSRUFURSBUQUJMRSBzdGF0aW9ucyhuYW1lIHRleHQsIG1ldHJlcyBpbnRlZ2VyKXoBBxcdHQGBR3RhYmxlcmVhZGluZ3NyZWFkaW5ncwJDUkVBVEUgVEFCTEUgcmVhZGluZ3MoaWQgaW50ZWdlciBwcmltYXJ5IGtleSwgc3RhdGlvbiB0ZXh0LCBoZWlnaHQgcmVhbCwgbm90ZSB0ZXh0LCByYXcgYmxvYikFAAAAAwHxAAAAAAYB+wH2AfEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAU5AAAABCYAAAADEw0AAAATAEIAAekB0gG7Aa0BiAFyAVkBSwE2AQ8A9wDqANMAvACWAIcAcQBbAEIAAAAAAAAAAAAAAAAAAAAAAAAAABcTBgAXBwAUVGlkZXNAEwAAAAAAAAAAAAAUEgYAEwcAEkZvZ0ASAAAAAAAAAAAAFBEGABUHABBMYW1wQBEAAAAAAAAAAA0QBgAXAQAOVGlkZXMEACQPBgATBysURm9nQA4AAAAAAABjaGVja2VkIGJ5IGhhbmQAAAAAFQ4GABUHABJMYW1wQAwAAAAAAAAAAAAVDQYAFwcAEFRpZGVzQAoAAAAAAAAAAAsMBgATAQAORm9nAwAWCwYAFQcAFExhbXBABgAAAAAAAAAAAAAlCgYAFwcrElRpZGVzQAQAAAAAAABjaGVja2VkIGJ5IGhhbmQAAAATCQYAEwcAEEZvZ0ACAAAAAAAAAAAMCAYAFQEADkxhbXACABcHBgAXBwAUVGlkZXM//AAAAAAAAAAAAAAUBgYAEwcAEkZvZz/4AAAAAAAAAAAAIwUGABUHKxBMYW1wP/QAAAAAAABjaGVja2VkIGJ5IGhhbmQAAAwEBgAXCQAOVGlkZXMAFQMGABMHABRGb2c/6AAAAAAAAAAAAAAVAgYAFQcAEkxhbXA/4AAAAAAAAAAAABUBBgAXBwAQVGlkZXM/0AAAAAAAAAAADQAAABMAPQAB4wHOAbYBngGRAWsBVAE9AS4BGADzANoAzAC3AJ8AeABrAFQAPQAAAAAAAAAAAAAAAAAAABUmBgAVBwASTGFtcEAjAAAAAAAAAAAAFSUGABcHABBUaWRlc0AigAAAAAAAAAALJAYAEwEADkZvZwkAJSMGABUHKxRMYW1wQCGAAAAAAABjaGVja2VkIGJ5IGhhbmQAAAAAFiIGABcHABJUaWRlc0AhAAAAAAAAAAAAEyEGABMHABBGb2dAIIAAAAAAAAAADCAGABUBAA5MYW1wCAAXHwYAFwcAFFRpZGVzQB8AAAAAAAAAAAAAIx4GABMHKxJGb2dAHgAAAAAAAGNoZWNrZWQgYnkgaGFuZAAAABQdBgAVBwAQTGFtcEAdAAAAAAAAAAANHAYAFwEADlRpZGVzBwAVGwYAEwcAFEZvZ0AbAAAAAAAAAAAAABUaBgAVBwASTGFtcEAaAAAAAAAAAAAAJBkGABcHKxBUaWRlc0AZAAAAAAAAY2hlY2tlZCBieSBoYW5kAAALGAYAEwEADkZvZwYAFhcGABUHABRMYW1wQBcAAAAAAAAAAAAAFhYGABcHABJUaWRlc0AWAAAAAAAAAAAAExUGABMHABBGb2dAFQAAAAAAAAAAGxQGABUBKw5MYW1wBWNoZWNrZWQgYnkgaGFuZAANAAAAEwA9AAHpAcsBtQGfAYYBeAFUATwBJAEXAQAA2gDDALQAngCIAGAAUgA9AAAAAAAAAAAAAAAAAAAAEzkGABMHABBGb2dALIAAAAAAAAAADDgGABUBAA5MYW1wDgAmNwYAFwcrFFRpZGVzQCuAAAAAAABjaGVja2VkIGJ5IGhhbmQAAAAAFDYGABMHABJGb2dAKwAAAAAAAAAAABQ1BgAVBwAQTGFtcEAqgAAAAAAAAAANNAYAFwEADlRpZGVzDQAVMwYAEwcAFEZvZ0ApgAAAAAAAAAAAACQyBgAVBysSTGFtcEApAAAAAAAAY2hlY2tlZCBieSBoYW5kAAAAFTEGABcHABBUaWRlc0AogAAAAAAAAAALMAYAEwEADkZvZwwAFi8GABUHABRMYW1wQCeAAAAAAAAAAAAAFi4GABcHABJUaWRlc0AnAAAAAAAAAAAAIi0GABMHKxBGb2dAJoAAAAAAAGNoZWNrZWQgYnkgaGFuZAAADCwGABUBAA5MYW1wCwAXKwYAFwcAFFRpZGVzQCWAAAAAAAAAAAAAFCoGABMHABJGb2dAJQAAAAAAAAAAABQpBgAVBwAQTGFtcEAkgAAAAAAAAAAcKAYAFwErDlRpZGVzCmNoZWNrZWQgYnkgaGFuZAAVJwYAEwcAFEZvZ0AjgAAAAAAAAAAAAA0AAAADAbQAAegB0AG0AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAaPAYAEwErDkZvZw9jaGVja2VkIGJ5IGhhbmQAFjsGABUHABRMYW1wQC2AAAAAAAAAAAAAFjoGABcHABJUaWRlc0AtAAAAAAAAAAAADQAAAAIB6wAB9gHrAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJAgMXAVRpZGVzDAgBAxMCRm9nALQ=";

/// What the database or the workbook of a scene is.
#[derive(Clone, Copy)]
enum Sample {
    Whole,
    Logged,
    Broken,
    /// Longer than is read unasked.
    Large,
    /// A file of a message.
    Attached,
}

/// The tab of a database.
fn database(app: &mut App, dark: bool, sample: Sample) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    match sample {
        Sample::Attached => main.open_attachment("sent-tides", "tides.db"),
        _ => main.open_surface(Surface::File("data/tides.db".to_owned())),
    }
    let url = json!({"relativeUrl": "/api/assets/token/tides.db", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    let bytes = base64::engine::general_purpose::STANDARD.decode(TIDE_LOG);
    let mut bytes = bytes.unwrap_or_default();
    match sample {
        Sample::Whole | Sample::Attached => {}
        // The header of a database that keeps a log beside it.
        Sample::Logged => {
            if let Some(versions) = bytes.get_mut(18..20) {
                versions.copy_from_slice(&[2, 2]);
            }
        }
        Sample::Broken => bytes = b"Not a database.".to_vec(),
        Sample::Large => return too_long(main),
    }
    fetched_bytes(main, &bytes);
}

/// The tab of a workbook.
fn workbook(app: &mut App, dark: bool, sample: Sample) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    match sample {
        Sample::Attached => main.open_attachment("sent-lamps", "lamps.xlsx"),
        _ => main.open_surface(Surface::File("data/lamps.xlsx".to_owned())),
    }
    let url = json!({"relativeUrl": "/api/assets/token/lamps.xlsx", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    match sample {
        Sample::Large => too_long(main),
        Sample::Broken => fetched_bytes(main, &sheets_scenes::locked()),
        _ => fetched_bytes(main, &sheets_scenes::lamps()),
    }
}

/// The file that was asked for last is longer than the app reads.
fn too_long(main: &mut Main) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let file = Err(Refusal {
            tag: String::new(),
            text: "length limit exceeded".to_owned(),
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// The tab of a font file, of the project or of a message: the app's own Inter, or bytes that are
/// no font.
fn font(app: &mut App, dark: bool, whole: bool, attached: bool) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    if attached {
        main.open_attachment("sent-lamp", "lamp.ttf");
    } else {
        main.open_surface(Surface::File("assets/lamp.ttf".to_owned()));
    }
    let url = json!({"relativeUrl": "/api/assets/token/lamp.ttf", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    let bytes: &[u8] = if whole {
        native_inter_bytes(1)
    } else {
        b"not a font"
    };
    fetched_bytes(main, bytes);
}

/// A file that is not text.
fn binary(app: &mut App, dark: bool) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    main.set_config(&json!({"availableEditors": ["zed", "file-manager"],
        "shellRevealInFileManager": true, "settings": {}}));
    main.open_surface(Surface::File("data/lamp.bin".to_owned()));
    if let Some(number) = asked(main, "projects.readFile") {
        let refusal = Refusal {
            tag: talia_native_client::file_link::BINARY.to_owned(),
            text: String::new(),
        };
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    }
}

/// Opens the panel's tab of a file that says `contents`.
fn file(app: &mut App, dark: bool, path: &str, contents: &str) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        open(main, path, contents);
    }
}

fn open(main: &mut Main, path: &str, contents: &str) {
    main.open_surface(Surface::File(path.to_owned()));
    answer(
        main,
        "projects.readFile",
        json!({
            "relativePath": path, "contents": contents,
            "byteLength": contents.len(), "truncated": false,
        }),
    );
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

/// The first `count` lines of a made-up log.
fn horns(count: usize) -> String {
    (1..=count)
        .map(|at| format!("{at:04} the horn sounded\n"))
        .collect()
}

/// A log longer than the read of a text file, of which the whole has come.
fn large(app: &mut App, dark: bool, whole: &str) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let path = "logs/foghorn.log";
    let beginning = horns(3);
    main.open_surface(Surface::File(path.to_owned()));
    answer(
        main,
        "projects.readFile",
        json!({"relativePath": path, "contents": beginning, "byteLength": 2_000_000,
            "truncated": true}),
    );
    answer(
        main,
        "assets.createUrl",
        json!({"relativeUrl": "/api/assets/token/foghorn.log", "expiresAt": 0}),
    );
    fetched(main, whole);
}

/// The same, where the rest does not arrive.
fn large_broken(app: &mut App) {
    tools(app, false);
    let Some(main) = app.main_mut() else { return };
    let path = "logs/foghorn.log";
    main.open_surface(Surface::File(path.to_owned()));
    answer(
        main,
        "projects.readFile",
        json!({"relativePath": path, "contents": horns(3), "byteLength": 2_000_000,
            "truncated": true}),
    );
    if let Some(number) = asked(main, "assets.createUrl") {
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: talia_native_client::NOT_REACHED.to_owned(),
                text: String::new(),
            }),
        });
    }
}

fn notebook(app: &mut App, dark: bool, contents: &str) {
    file(app, dark, "notes/tides.ipynb", contents);
}

/// A blue picture of 160 by 60, and the head of one of 30000 by 30000.
const WATER: &str = "iVBORw0KGgoAAAANSUhEUgAAAKAAAAA8CAIAAABuCSZCAAAAp0lEQVR4nO3RAQkAIBDAwM9lNXPaxxQijIMLMNisfQib7wU8ZXCcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEGxxkcZ3CcwXEXlmu6WAvsmAUAAAAASUVORK5CYII=";
const VAST: &str =
    "iVBORw0KGgoAAAANSUhEUgAAdTAAAHUwCAIAAADpRW/tAAAACElEQVR4nAMAAAAAAUgGidIAAAAASUVORK5CYII=";

/// A made-up notebook: words, code with what it printed and failed with, and enough cells to have
/// more than are shown at first.
fn tides() -> String {
    let mut cells = vec![
        json!({"cell_type": "markdown", "source": ["# Tides\n", "High water at **four**, says tide@example.com in [the tables](https://example.com/tides)."]}),
        json!({"cell_type": "code", "source": "print(height, \"192.0.2.7\")", "outputs": [
            {"output_type": "stream", "name": "stdout", "text": "4.2 m, sent to out@example.com\n"},
            {"output_type": "error", "ename": "ValueError", "evalue": "no tide at 198.51.100.4", "traceback": []},
            {"output_type": "display_data", "data": {"image/png": WATER}},
            {"output_type": "display_data", "data": {"image/png": VAST}},
        ]}),
    ];
    cells.extend((0..20).map(|at| json!({"cell_type": "code", "source": format!("row = {at}")})));
    json!({"nbformat": 4, "metadata": {"language_info": {"name": "python"}}, "cells": cells})
        .to_string()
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
            json!({
                "relativePath": path, "contents": theirs,
                "byteLength": theirs.len(), "truncated": false,
            }),
        );
    }
}

fn table(app: &mut App, dark: bool, contents: &str) {
    file(app, dark, "parts.csv", contents);
}
