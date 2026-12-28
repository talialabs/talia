//! Made-up workbooks for the pictures and the tests of the File tab.

use std::fmt::Write as _;

use serde_json::json;

use crate::app::App;
use crate::app::right::Surface;
use crate::file_tools_scenes::{Sample, answer, fetched_bytes, too_long};
use crate::scenes::{Scene, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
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
];

const NAMES: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";

/// Plain cells, a title, the names of the columns, two decimals.
const STYLES: &str = r##"<numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00"/></numFmts>
<fonts count="3"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="16"/><color rgb="FF1F3864"/><name val="Calibri"/></font><font><b/><sz val="11"/><color rgb="FFFFFFFF"/><name val="Calibri"/></font></fonts>
<fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FF2F5597"/></patternFill></fill></fills>
<borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs>
<cellXfs count="4"><xf fontId="0" fillId="0" borderId="0"/><xf fontId="1" fillId="0" borderId="0" applyFont="1"/><xf fontId="2" fillId="2" borderId="0" applyFont="1" applyFill="1"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/></cellXfs>"##;

fn words(cell: &str, style: u8, words: &str) -> String {
    format!(r#"<c r="{cell}" s="{style}" t="inlineStr"><is><t>{words}</t></is></c>"#)
}

fn number(cell: &str, style: u8, value: impl std::fmt::Display) -> String {
    format!(r#"<c r="{cell}" s="{style}"><v>{value}</v></c>"#)
}

/// The lamps of a harbour, eighty rows of them under a title and the names of the columns, which
/// stay in place, and a second sheet of oil.
#[must_use]
pub fn lamps() -> Vec<u8> {
    const PLACES: [&str; 5] = [
        "North pier",
        "South pier",
        "Fish market",
        "Ferry",
        "Bell rock",
    ];
    let mut rows = format!(
        r#"<row r="1" ht="24" customHeight="1">{}</row><row r="2">{}{}{}{}</row>"#,
        words("A1", 1, "Lamps of the harbour"),
        words("A2", 2, "Lamp"),
        words("B2", 2, "Place"),
        words("C2", 2, "Hours"),
        words("D2", 2, "Oil, litres"),
    );
    for lamp in 1..=80_u32 {
        let row = lamp + 2;
        let hours = 9 + lamp * 7 % 6;
        let _ = write!(
            rows,
            r#"<row r="{row}">{}{}{}{}</row>"#,
            words(&format!("A{row}"), 0, &format!("Lamp {lamp}")),
            words(&format!("B{row}"), 0, PLACES[lamp as usize % 5]),
            number(&format!("C{row}"), 0, hours),
            number(&format!("D{row}"), 3, f64::from(hours * 45) / 100.0),
        );
    }
    let lamps = format!(
        r#"<worksheet xmlns="{NAMES}"><sheetViews><sheetView workbookViewId="0"><pane xSplit="1" ySplit="2" topLeftCell="B3" state="frozen"/></sheetView></sheetViews><cols><col min="1" max="1" width="14" customWidth="1"/><col min="2" max="2" width="16" customWidth="1"/></cols><sheetData>{rows}</sheetData><mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells></worksheet>"#
    );
    let oil = format!(
        r#"<worksheet xmlns="{NAMES}"><sheetData><row r="1">{}{}</row><row r="2">{}{}</row></sheetData></worksheet>"#,
        words("A1", 2, "Barrel"),
        words("B1", 2, "Litres"),
        words("A2", 0, "The old one"),
        number("B2", 3, 1_240.5),
    );
    let types = format!(
        r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{TYPE}.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="{TYPE}.styles+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{TYPE}.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="{TYPE}.worksheet+xml"/></Types>"#
    );
    let list = |ones: &[(&str, &str, &str)]| {
        let ones: String = { ones.iter() }
            .map(|(id, kind, target)| {
                format!(r#"<Relationship Id="{id}" Type="{RELATIONS}/{kind}" Target="{target}"/>"#)
            })
            .collect();
        format!(r#"<Relationships xmlns="{PACKAGE}/relationships">{ones}</Relationships>"#)
    };
    let package = list(&[("r1", "officeDocument", "xl/workbook.xml")]);
    let relations = list(&[
        ("r1", "worksheet", "worksheets/sheet1.xml"),
        ("r2", "worksheet", "worksheets/sheet2.xml"),
        ("r3", "styles", "styles.xml"),
    ]);
    let book = format!(
        r#"<workbook xmlns="{NAMES}" xmlns:r="{RELATIONS}"><sheets><sheet name="Lamps" sheetId="1" r:id="r1"/><sheet name="Oil" sheetId="2" r:id="r2"/></sheets></workbook>"#
    );
    let styles = format!(r#"<styleSheet xmlns="{NAMES}">{STYLES}</styleSheet>"#);
    talia_native_office::made(&[
        ("[Content_Types].xml", &types),
        ("_rels/.rels", &package),
        ("xl/workbook.xml", &book),
        ("xl/_rels/workbook.xml.rels", &relations),
        ("xl/styles.xml", &styles),
        ("xl/worksheets/sheet1.xml", &lamps),
        ("xl/worksheets/sheet2.xml", &oil),
    ])
}

/// The beginning of a file that Excel locked with a password.
#[must_use]
pub fn locked() -> Vec<u8> {
    let mut bytes = vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
    bytes.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    bytes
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
        Sample::Broken => fetched_bytes(main, &locked()),
        _ => fetched_bytes(main, &lamps()),
    }
}
