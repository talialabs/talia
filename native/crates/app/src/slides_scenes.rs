//! Made-up presentations for the pictures and the tests of the File tab.

use std::fmt::Write as _;

use serde_json::json;

use crate::app::App;
use crate::app::right::Surface;
use crate::file_tools_scenes::{Sample, answer, fetched_bytes, too_long};
use crate::scenes::{Scene, tools};
use crate::sheets_scenes::locked;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("file-slides", |app| slides(app, false, Sample::Whole)),
    ("file-slides-dark", |app| slides(app, true, Sample::Whole)),
    ("file-slides-locked", |app| {
        slides(app, false, Sample::Broken)
    }),
    ("file-slides-large", |app| slides(app, false, Sample::Large)),
    ("file-slides-attachment", |app| {
        slides(app, false, Sample::Attached)
    }),
];

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const SLIDES: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml";
/// A point of a slide, of which it has 960 by 540.
const POINT: u32 = 9_525;

/// A box at `[left, top, width, height]`, filled with a colour or not, with lines of text of a size
/// in points and a colour.
fn shape(
    at: [u32; 4],
    form: &str,
    fill: Option<&str>,
    size: u32,
    ink: &str,
    lines: &[&str],
) -> String {
    let [x, y, width, height] = at.map(|at| at * POINT);
    let fill = fill.map_or_else(
        || "<a:noFill/>".to_owned(),
        |fill| format!(r#"<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>"#),
    );
    let lines: String = { lines.iter() }
        .map(|line| {
            format!(
                r#"<a:p><a:r><a:rPr sz="{}"><a:solidFill><a:srgbClr val="{ink}"/></a:solidFill></a:rPr><a:t>{line}</a:t></a:r></a:p>"#,
                size * 100
            )
        })
        .collect();
    let lines = if lines.is_empty() {
        "<a:p/>".to_owned()
    } else {
        lines
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="Shape"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm><a:prstGeom prst="{form}"><a:avLst/></a:prstGeom>{fill}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle/>{lines}</p:txBody></p:sp>"#,
        2 + at[0] + at[1] * 1_000
    )
}

/// One slide: what it holds, whether it is hidden, and the speaker's notes.
pub struct Made<'a> {
    pub shapes: String,
    pub is_hidden: bool,
    pub notes: &'a str,
}

fn part(tag: &str, show: &str, shapes: &str) -> String {
    format!(
        r#"<p:{tag} xmlns:p="{SLIDES}" xmlns:a="{DRAWING}" xmlns:r="{RELATIONS}"{show}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld></p:{tag}>"#
    )
}

fn relations(ones: &str) -> String {
    format!(r#"<Relationships xmlns="{PACKAGE}/relationships">{ones}</Relationships>"#)
}

#[must_use]
pub fn made(slides: &[Made]) -> Vec<u8> {
    let (mut list, mut links, mut types) = (String::new(), String::new(), String::new());
    let mut parts = Vec::new();
    for (index, slide) in slides.iter().enumerate() {
        let number = index + 1;
        // Writing to a string cannot fail.
        let _ = write!(list, r#"<p:sldId id="{}" r:id="r{number}"/>"#, 255 + number);
        let _ = write!(
            links,
            r#"<Relationship Id="r{number}" Type="{RELATIONS}/slide" Target="slides/slide{number}.xml"/>"#
        );
        let _ = write!(
            types,
            r#"<Override PartName="/ppt/slides/slide{number}.xml" ContentType="{TYPE}.slide+xml"/>"#
        );
        let show = if slide.is_hidden { r#" show="0""# } else { "" };
        parts.push((
            format!("ppt/slides/slide{number}.xml"),
            part("sld", show, &slide.shapes),
        ));
        if slide.notes.is_empty() {
            continue;
        }
        let _ = write!(
            types,
            r#"<Override PartName="/ppt/notesSlides/notesSlide{number}.xml" ContentType="{TYPE}.notesSlide+xml"/>"#
        );
        let notes = format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>"#,
            slide.notes
        );
        parts.push((
            format!("ppt/notesSlides/notesSlide{number}.xml"),
            part("notes", "", &notes),
        ));
        parts.push((
            format!("ppt/slides/_rels/slide{number}.xml.rels"),
            relations(&format!(
                r#"<Relationship Id="n" Type="{RELATIONS}/notesSlide" Target="../notesSlides/notesSlide{number}.xml"/>"#
            )),
        ));
    }
    parts.extend([
        (
            "[Content_Types].xml".to_owned(),
            format!(
                r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/ppt/presentation.xml" ContentType="{TYPE}.presentation.main+xml"/>{types}</Types>"#
            ),
        ),
        (
            "_rels/.rels".to_owned(),
            relations(&format!(
                r#"<Relationship Id="r1" Type="{RELATIONS}/officeDocument" Target="ppt/presentation.xml"/>"#
            )),
        ),
        (
            "ppt/_rels/presentation.xml.rels".to_owned(),
            relations(&links),
        ),
        (
            "ppt/presentation.xml".to_owned(),
            format!(
                r#"<p:presentation xmlns:p="{SLIDES}" xmlns:r="{RELATIONS}"><p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx="{}" cy="{}"/></p:presentation>"#,
                960 * POINT,
                540 * POINT
            ),
        ),
    ]);
    let parts: Vec<(&str, &str)> = { parts.iter() }
        .map(|(path, words)| (path.as_str(), words.as_str()))
        .collect();
    talia_native_office::made(&parts)
}

/// The words on the second slide.
pub const ROUND: [&str; 3] = [
    "Trim the wick before dusk",
    "Fill the tank by day",
    "Test the horn on Mondays",
];
/// What the speaker says to it.
pub const SAID: &str = "Hold up the old lamp here, and wait for the questions.";

/// How the lamps of a harbour are kept, in four slides, the last of which is hidden.
#[must_use]
pub fn harbour() -> Vec<u8> {
    let navy = "1F3864";
    let title = |words: &str| shape([60, 40, 840, 70], "rect", None, 32, navy, &[words]);
    let bar = |left: u32, high: u32, place: &str| {
        shape(
            [left, 440 - high, 140, high],
            "rect",
            Some("2F5597"),
            16,
            "FFFFFF",
            &[place],
        )
    };
    made(&[
        Made {
            shapes: [
                shape([0, 0, 960, 540], "rect", Some(navy), 12, "FFFFFF", &[]),
                shape(
                    [700, 90, 170, 170],
                    "ellipse",
                    Some("FFC000"),
                    12,
                    navy,
                    &[],
                ),
                shape(
                    [60, 220, 620, 140],
                    "rect",
                    None,
                    40,
                    "FFFFFF",
                    &["Lamps of the harbour", "How they are kept"],
                ),
            ]
            .concat(),
            is_hidden: false,
            notes: "",
        },
        Made {
            shapes: title("The evening round")
                + &shape([60, 140, 840, 300], "rect", None, 24, "404040", &ROUND),
            is_hidden: false,
            notes: SAID,
        },
        Made {
            shapes: [
                title("Oil of a night, in litres"),
                bar(100, 130, "Ferry"),
                bar(300, 210, "South pier"),
                bar(500, 260, "North pier"),
                bar(700, 170, "Bell rock"),
            ]
            .concat(),
            is_hidden: false,
            notes: "",
        },
        Made {
            shapes: title("What the horn costs"),
            is_hidden: true,
            notes: "Only when somebody asks.",
        },
    ])
}

/// The tab of a presentation.
fn slides(app: &mut App, dark: bool, sample: Sample) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    match sample {
        Sample::Attached => main.open_attachment("sent-harbour", "harbour.pptx"),
        _ => main.open_surface(Surface::File("docs/harbour.pptx".to_owned())),
    }
    let url = json!({"relativeUrl": "/api/assets/token/harbour.pptx", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    match sample {
        Sample::Large => too_long(main),
        Sample::Broken => fetched_bytes(main, &locked()),
        _ => fetched_bytes(main, &harbour()),
    }
}
