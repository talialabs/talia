//! Workbooks as this crate reads and draws them. They are made here: no workbook of anyone is kept.

use std::fmt::Write as _;

use talia_native_sheets::{Book, Layout, MAX_SHEETS, MAX_WORDS, Picture, Refused, made};

const NAMES: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A workbook of these sheets: their names, whether they are hidden, and what they hold.
fn book(sheets: &[(&str, bool, &str)]) -> Vec<u8> {
    let (mut list, mut relations, mut types) = (String::new(), String::new(), String::new());
    let mut parts = Vec::new();
    for (index, (name, hidden, words)) in sheets.iter().enumerate() {
        let number = index + 1;
        let state = if *hidden { r#" state="hidden""# } else { "" };
        let _ = write!(
            list,
            r#"<sheet name="{name}" sheetId="{number}"{state} r:id="r{number}"/>"#
        );
        let _ = write!(
            relations,
            r#"<Relationship Id="r{number}" Type="{RELATIONS}/worksheet" Target="worksheets/sheet{number}.xml"/>"#
        );
        let _ = write!(
            types,
            r#"<Override PartName="/xl/worksheets/sheet{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        );
        parts.push((
            format!("xl/worksheets/sheet{number}.xml"),
            format!(r#"<worksheet xmlns="{NAMES}">{words}</worksheet>"#),
        ));
    }
    let package = "http://schemas.openxmlformats.org/package/2006";
    parts.extend([
        (
            "[Content_Types].xml".to_owned(),
            format!(
                r#"<Types xmlns="{package}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>{types}</Types>"#
            ),
        ),
        (
            "_rels/.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="r1" Type="{RELATIONS}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            format!(r#"<Relationships xmlns="{package}/relationships">{relations}</Relationships>"#),
        ),
        (
            "xl/workbook.xml".to_owned(),
            format!(
                r#"<workbook xmlns="{NAMES}" xmlns:r="{RELATIONS}"><bookViews><workbookView activeTab="{}"/></bookViews><sheets>{list}</sheets></workbook>"#,
                sheets.len() - 1
            ),
        ),
    ]);
    let parts: Vec<(&str, &str)> = { parts.iter() }
        .map(|(path, words)| (path.as_str(), words.as_str()))
        .collect();
    made(&parts)
}

fn words(row: usize, cells: &[&str]) -> String {
    let cells: String = { cells.iter() }
        .map(|cell| format!(r#"<c t="inlineStr"><is><t>{cell}</t></is></c>"#))
        .collect();
    format!(r#"<row r="{row}">{cells}</row>"#)
}

/// Rows of lamps, a frozen head of one row and one column, two merged cells.
fn lamps(rows: usize) -> String {
    let mut data = words(1, &["Lamp", "Hours", "Note"]);
    for row in 2..=rows {
        data += &words(row, &[&format!("Lamp {row}"), "14", "lit"]);
    }
    format!(
        r#"<sheetViews><sheetView workbookViewId="0"><pane xSplit="1" ySplit="1" topLeftCell="B2" state="frozen"/></sheetView></sheetViews><cols><col min="1" max="1" width="20" customWidth="1"/></cols><sheetData>{data}</sheetData><mergeCells count="1"><mergeCell ref="E3:F4"/></mergeCells>"#
    )
}

fn refused(bytes: &[u8]) -> Refused {
    match Book::open(bytes) {
        Ok(_) => panic!("it opened"),
        Err(why) => why,
    }
}

/// How many pixels are dark.
fn ink(picture: &Picture) -> usize {
    let pixels = picture.rgba.as_chunks::<4>().0.iter();
    pixels.filter(|pixel| pixel[0] < 100).count()
}

/// The largest difference of two pictures in any colour. The edge of a line may be rounded another
/// way.
fn furthest(one: &[u8], other: &[u8]) -> u8 {
    assert_eq!(one.len(), other.len());
    let pairs = one.iter().zip(other);
    pairs
        .map(|(one, other)| one.abs_diff(*other))
        .max()
        .unwrap_or(0)
}

#[test]
fn a_workbook_says_its_sheets_and_where_their_cells_are() {
    let bytes = book(&[
        ("Lamps", false, &lamps(80)),
        ("Secret", true, "<sheetData/>"),
        ("Empty &amp; open", false, "<sheetData/>"),
    ]);
    let book = Book::open(&bytes).expect("it opens");
    assert_eq!(book.names(), ["Lamps", "Empty & open"]);
    assert_eq!(book.active(), 1);
    let Layout {
        columns,
        rows,
        frozen,
        merged,
        is_cut,
        ..
    } = book.layout(0).expect("the first");
    // The eighty rows and two empty ones; as many columns as a sheet shows at least.
    assert_eq!((rows.len(), columns.len()), (83, 27));
    assert_eq!((frozen, is_cut), ([1, 1], false));
    assert_eq!(merged, [[2, 4, 3, 5]]);
    assert_eq!((rows[0], rows[2]), (0.0, 40.0));
    // The first column is twice as wide as the others.
    assert!(columns[1] > 1.9 * (columns[3] - columns[2]), "{columns:?}");
    assert!(columns.is_sorted() && rows.is_sorted());
    assert_eq!(book.layout(2), None);
}

#[test]
fn a_part_of_a_sheet_is_drawn_and_its_neighbours_fit() {
    let book = Book::open(&book(&[("Lamps", false, &lamps(80))])).expect("it opens");
    let whole = book.draw(0, [0, 0, 400, 1_200], 1.0).expect("the whole");
    assert_eq!((whole.width, whole.height), (400, 1_200));
    assert!(ink(&whole) > 500, "{}", ink(&whole));
    // What lies far down is the same drawn alone, though the head is frozen.
    let part = book.draw(0, [0, 900, 400, 200], 1.0).expect("a part");
    let line = 400 * 4;
    let same = &whole.rgba[900 * line..1_100 * line];
    assert!(
        furthest(&part.rgba, same) <= 4,
        "{}",
        furthest(&part.rgba, same)
    );
    // A pixel further down is another picture.
    let shifted = &whole.rgba[901 * line..1_101 * line];
    assert!(furthest(&part.rgba, shifted) > 100);
    let sharp = book.draw(0, [0, 0, 100, 50], 2.0).expect("a sharp one");
    assert_eq!((sharp.width, sharp.height), (200, 100));
    assert_eq!(book.draw(1, [0, 0, 10, 10], 1.0), None);
}

/// The words of a cell go on over the empty cells after it, also where another picture begins.
#[test]
fn long_words_go_on_in_the_next_part() {
    let long = "The lamp is lit at dusk and put out at dawn. ".repeat(6);
    let sheet = format!("<sheetData>{}</sheetData>", words(1, &[&long]));
    let book = Book::open(&book(&[("Lamps", false, &sheet)])).expect("it opens");
    let far = book.draw(0, [600, 0, 200, 20], 1.0).expect("a part");
    assert!(ink(&far) > 50, "{}", ink(&far));
}

/// A title over all columns goes on after the frozen ones, and the cells are what they were.
#[test]
fn a_title_goes_on_after_the_frozen_cells() {
    let sheet = |pane: &str| {
        let title = words(1, &["The lamps of the harbour in winter"]);
        let sum = r#"<row r="2"><c><v>14</v></c><c><f>A2*2</f><v>28</v></c></row>"#;
        let sheet = format!(
            r#"<sheetViews><sheetView workbookViewId="0">{pane}</sheetView></sheetViews><sheetData>{title}{sum}</sheetData><mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells>"#
        );
        Book::open(&book(&[("Lamps", false, &sheet)])).expect("it opens")
    };
    let plain = sheet("");
    let frozen = sheet(r#"<pane xSplit="1" ySplit="1" topLeftCell="C4" state="frozen"/>"#);
    let layout = frozen.layout(0).expect("the sheet");
    assert_eq!(layout.frozen, [1, 1]);
    // From the first cell after the frozen ones, B2, to C4.
    let right = layout.columns[2] - layout.columns[1];
    let down = layout.rows[3] - layout.rows[1];
    assert_eq!(layout.start, [right, down]);
    let after = [layout.columns[1].ceil() as u32 + 2, 0, 100, 20];
    let picture = frozen.draw(0, after, 1.0).expect("a part");
    assert!(ink(&picture) > 50, "{}", ink(&picture));
    assert_eq!(Some(picture), plain.draw(0, after, 1.0));
    assert_eq!(frozen.words(0, [0, 0, 1, 3]), plain.words(0, [0, 0, 1, 3]));
}

#[test]
fn cells_are_copied_as_other_apps_paste_them() {
    let sheet = format!(
        "<sheetData>{}{}</sheetData>",
        words(1, &["Lamp", "say &quot;lit&quot;"]),
        r#"<row r="2"><c><v>14.5</v></c><c t="b"><v>1</v></c></row>"#
    );
    let book = Book::open(&book(&[("Lamps", false, &sheet)])).expect("it opens");
    let copied = book.words(0, [0, 0, 1, 2]).expect("the words");
    assert_eq!(copied, "Lamp\t\"say \"\"lit\"\"\"\t\n14.5\tTRUE\t");
    // In more than one go.
    let many = book.words(0, [0, 0, 1_999, 99]).expect("many");
    assert_eq!(many.lines().count(), 2_000);
    let most = u32::try_from(MAX_WORDS).expect("a number");
    assert_eq!(book.words(0, [0, 0, most, 0]), None);
}

#[test]
fn a_file_that_is_no_workbook_or_too_much_is_refused() {
    let sheet = |words: &str| refused(&book(&[("One", false, words)]));
    assert_eq!(refused(b"PK\x03\x04 nothing"), Refused::Damaged);
    assert_eq!(refused(b""), Refused::Damaged);
    assert_eq!(
        refused(&made(&[("word/document.xml", "<a/>")])),
        Refused::Other
    );
    let old = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, 0, 0];
    assert_eq!(refused(&old), Refused::Other);
    let mut locked = old.to_vec();
    locked.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(refused(&locked), Refused::Locked);

    let far = r#"<sheetData><row r="250001"><c r="A250001"><v>1</v></c></row></sheetData>"#;
    assert_eq!(sheet(far), Refused::TooManyRows);
    let wide = r#"<sheetData><row r="1"><c r="XFD1"/></row><row r="8000"><c r="A8000"/></row></sheetData>"#;
    assert_eq!(sheet(wide), Refused::TooManyCells);
    let deep = format!("<sheetData/>{}{}", "<x>".repeat(70), "</x>".repeat(70));
    assert_eq!(sheet(&deep), Refused::TooLarge);
    let entity = r#"<!DOCTYPE a [<!ENTITY b "c">]><a/>"#;
    assert_eq!(
        refused(&made(&[("xl/workbook.xml", entity)])),
        Refused::Declarations
    );
    // A small file that unpacks to a great deal.
    let bomb = " ".repeat(12 * 1024 * 1024);
    let bomb = made(&[("xl/workbook.xml", "<workbook/>"), ("x.bin", &bomb)]);
    assert!(bomb.len() < 40_000, "{}", bomb.len());
    assert_eq!(refused(&bomb), Refused::TooLarge);
}

#[test]
fn of_a_wide_sheet_the_first_columns_are_shown() {
    let sheet =
        r#"<sheetData><row r="1"><c r="A1"><v>1</v></c><c r="AMK1"><v>2</v></c></row></sheetData>"#;
    let book = Book::open(&book(&[("Wide", false, sheet)])).expect("it opens");
    let layout = book.layout(0).expect("the sheet");
    assert_eq!((layout.columns.len(), layout.is_cut), (1_025, true));
}

/// The engine reads a sheet whatever its file and its outermost element are called.
#[test]
fn a_sheet_by_another_name_has_the_same_limits() {
    let renamed = |words: &str| {
        let parts = ooxml_opc::unzip_parts(&book(&[("One", false, "<sheetData/>")]));
        let mut parts = parts.expect("the parts");
        for (path, part) in &mut parts {
            if path == "xl/worksheets/sheet1.xml" {
                "xl/worksheets/sheet1.bin".clone_into(path);
                *part = words.as_bytes().to_vec();
            } else {
                let words = String::from_utf8_lossy(part).replace("sheet1.xml", "sheet1.bin");
                *part = words.into_bytes();
            }
        }
        ooxml_opc::rezip_parts(&parts).expect("a file")
    };
    let far = r#"<sheetData><row r="250001"><c r="A250001"/></row></sheetData>"#;
    for root in ["worksheet", "x"] {
        let words = format!(r#"<{root} xmlns="{NAMES}">{far}</{root}>"#);
        assert_eq!(refused(&renamed(&words)), Refused::TooManyRows);
    }
    let words = "<!DOCTYPE x><x><sheetData/></x>";
    assert_eq!(refused(&renamed(words)), Refused::Declarations);
}

/// A picture may begin with a declaration, and may hold any word.
#[test]
fn a_picture_with_a_declaration_is_no_reason_to_refuse() {
    let parts = ooxml_opc::unzip_parts(&book(&[("One", false, "<sheetData/>")]));
    let mut parts = parts.expect("the parts");
    let picture = "<!DOCTYPE svg><svg><text>sheetData</text></svg>";
    parts.push(("xl/media/lamp.svg".to_owned(), picture.into()));
    let bytes = ooxml_opc::rezip_parts(&parts).expect("a file");
    assert!(Book::open(&bytes).is_ok());
}

/// Each of them is a tab, also when they all name one part.
#[test]
fn no_more_sheets_are_opened_than_the_limit() {
    let list: String = (0..=MAX_SHEETS)
        .map(|at| {
            format!(
                r#"<sheet name="Sheet {at}" sheetId="{}" r:id="r1"/>"#,
                at + 1
            )
        })
        .collect();
    let words = format!(
        r#"<workbook xmlns="{NAMES}" xmlns:r="{RELATIONS}"><sheets>{list}</sheets></workbook>"#
    );
    let one = book(&[("One", false, "<sheetData/>")]);
    let mut parts = ooxml_opc::unzip_parts(&one).expect("the parts");
    for (path, part) in &mut parts {
        if path == "xl/workbook.xml" {
            *part = words.clone().into_bytes();
        }
    }
    let many = ooxml_opc::rezip_parts(&parts).expect("a file");
    assert_eq!(refused(&many), Refused::NoSheets);
}

/// A title merged over all the columns there can be ends where the sheet does.
#[test]
fn a_merged_range_ends_with_the_sheet() {
    let sheet = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="A1:XFD1"/></mergeCells>"#;
    let book = Book::open(&book(&[("Wide", false, sheet)])).expect("it opens");
    let layout = book.layout(0).expect("the sheet");
    assert_eq!(layout.merged, [[0, 0, 0, 1_023]]);
}
