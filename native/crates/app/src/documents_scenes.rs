//! A made-up Word document for the pictures and the tests of the File tab.

use serde_json::json;

use crate::app::App;
use crate::app::right::Surface;
use crate::file_tools_scenes::{Sample, answer, fetched_bytes, too_long};
use crate::scenes::{Scene, tools};
use crate::sheets_scenes::locked;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("file-document", |app| document(app, false, Sample::Whole)),
    ("file-document-dark", |app| {
        document(app, true, Sample::Whole)
    }),
    ("file-document-locked", |app| {
        document(app, false, Sample::Broken)
    }),
    ("file-document-large", |app| {
        document(app, false, Sample::Large)
    }),
    ("file-document-attachment", |app| {
        document(app, false, Sample::Attached)
    }),
    ("file-document-long", |app| {
        opened(app, false, Sample::Whole, &long());
    }),
];

const WORDS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

/// The first paragraph of the document.
pub const KEEPING: &str = "The three lamps of the harbour are lit at dusk and put out at dawn. \
                           Whoever has the watch looks at each of them once in the night, and \
                           writes down the oil that is left.";

/// A paragraph; `about` is how its letters look.
#[must_use]
pub fn paragraph(about: &str, words: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:spacing w:after="160"/></w:pPr><w:r><w:rPr>{about}</w:rPr><w:t xml:space="preserve">{words}</w:t></w:r></w:p>"#
    )
}

/// A page, so wide and high in twentieths of a point, of 72 to an inch.
#[must_use]
pub fn section(width: u32, height: u32) -> String {
    format!(
        r#"<w:sectPr><w:footerReference w:type="default" r:id="r2"/><w:pgSz w:w="{width}" w:h="{height}"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#
    )
}

/// A document file with this in it.
#[must_use]
pub fn made(body: &str) -> Vec<u8> {
    let types = format!(
        r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{TYPE}.document.main+xml"/><Override PartName="/word/footer1.xml" ContentType="{TYPE}.footer+xml"/></Types>"#
    );
    let one = |id: &str, kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="{id}" Type="{RELATIONS}/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let document = format!(
        r#"<w:document xmlns:w="{WORDS}" xmlns:r="{RELATIONS}"><w:body>{body}</w:body></w:document>"#
    );
    let footer = format!(
        r#"<w:ftr xmlns:w="{WORDS}">{}</w:ftr>"#,
        paragraph(r#"<w:color w:val="808080"/>"#, "Harbour office")
    );
    talia_native_office::made(&[
        ("[Content_Types].xml", &types),
        (
            "_rels/.rels",
            &one("r1", "officeDocument", "word/document.xml"),
        ),
        (
            "word/_rels/document.xml.rels",
            &one("r2", "footer", "footer1.xml"),
        ),
        ("word/document.xml", &document),
        ("word/footer1.xml", &footer),
    ])
}

/// How the lamps are kept: two pages upright and one across.
#[must_use]
pub fn harbour() -> Vec<u8> {
    let title = r#"<w:b/><w:color w:val="1F3864"/><w:sz w:val="44"/>"#;
    let head = r#"<w:b/><w:color w:val="2F5496"/><w:sz w:val="28"/>"#;
    let cell = |words: &str, fill: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:shd w:val="clear" w:color="auto" w:fill="{fill}"/></w:tcPr><w:p><w:r><w:t>{words}</w:t></w:r></w:p></w:tc>"#
        )
    };
    let rows: String = [
        (["Lamp", "Barrels", "Lit"], "D9E2F3"),
        (["North pier", "12", "yes"], "auto"),
        (["South pier", "9", "yes"], "auto"),
        (["Bell rock", "6", "no"], "auto"),
    ]
    .map(|(row, fill)| {
        let cells: String = row.map(|words| cell(words, fill)).concat();
        format!("<w:tr>{cells}</w:tr>")
    })
    .concat();
    let edge =
        |side: &str| format!(r#"<w:{side} w:val="single" w:sz="4" w:space="0" w:color="8EAADB"/>"#);
    let edges = ["top", "left", "bottom", "right", "insideH", "insideV"].map(edge);
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblBorders>{}</w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>{rows}</w:tbl>"#,
        edges.concat()
    );
    let next = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    made(
        &[
            paragraph(title, "Lamps of the harbour"),
            paragraph("", KEEPING),
            paragraph(head, "The oil"),
            table,
            paragraph("", ""),
            paragraph("<w:i/>", "Counted on the first of the month."),
            next.to_owned(),
            paragraph(head, "The evening round"),
            paragraph("", "Trim the wick before dusk, and fill the tank by day."),
            format!("<w:p><w:pPr>{}</w:pPr></w:p>", section(12_240, 15_840)),
            paragraph(head, "Where the ferry turns"),
            paragraph("", "The page of the map lies across."),
            section(15_840, 12_240),
        ]
        .concat(),
    )
}

/// A book of the watch with 40 pages, of which the end is too long to be shown.
#[must_use]
pub fn long() -> Vec<u8> {
    let head = r#"<w:b/><w:color w:val="2F5496"/><w:sz w:val="28"/>"#;
    let next = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let nights: String = (1..=40)
        .map(|night| {
            let words = paragraph("", KEEPING).repeat(5);
            let next = if night < 40 { next } else { "" };
            format!(
                "{}{words}{next}",
                paragraph(head, &format!("Night {night}"))
            )
        })
        .collect();
    let end = paragraph("", &"The lamp is lit. ".repeat(10_000));
    made(&format!("{nights}{end}{}", section(12_240, 15_840)))
}

/// The tab of a document.
fn document(app: &mut App, dark: bool, sample: Sample) {
    opened(app, dark, sample, &harbour());
}

fn opened(app: &mut App, dark: bool, sample: Sample, file: &[u8]) {
    tools(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    let Some(main) = app.main_mut() else { return };
    match sample {
        Sample::Attached => main.open_attachment("sent-harbour", "harbour.docx"),
        _ => main.open_surface(Surface::File("docs/harbour.docx".to_owned())),
    }
    let url = json!({"relativeUrl": "/api/assets/token/harbour.docx", "expiresAt": 1});
    answer(main, "assets.createUrl", url);
    match sample {
        Sample::Large => too_long(main),
        Sample::Broken => fetched_bytes(main, &locked()),
        _ => fetched_bytes(main, file),
    }
}
