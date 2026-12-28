//! Word documents.

use std::fmt::Write as _;

use talia_native_office::document::{Document, Laid, MAX_PAGES};
use talia_native_office::slides::Line;
use talia_native_office::{Picture, Refused, made};

use crate::ink;

const WORDS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const NEXT_PAGE: &str = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;

/// A paragraph, with what is said about it and about its letters.
fn paragraph(about: &str, letters: &str, words: &str) -> String {
    format!(
        r#"<w:p><w:pPr>{about}</w:pPr><w:r><w:rPr>{letters}</w:rPr><w:t xml:space="preserve">{words}</w:t></w:r></w:p>"#
    )
}

fn plain(words: &str) -> String {
    paragraph("", "", words)
}

/// A page so wide and high, in twentieths of a point.
fn section(width: u32, height: u32) -> String {
    format!(r#"<w:sectPr><w:pgSz w:w="{width}" w:h="{height}"/></w:sectPr>"#)
}

fn parts(body: &str) -> Vec<(String, String)> {
    let types = format!(
        r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
    );
    let relations = format!(
        r#"<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="r1" Type="{RELATIONS}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let document = format!(
        r#"<w:document xmlns:w="{WORDS}" xmlns:r="{RELATIONS}"><w:body>{body}</w:body></w:document>"#
    );
    [
        ("[Content_Types].xml", types),
        ("_rels/.rels", relations),
        ("word/document.xml", document),
    ]
    .map(|(path, words)| (path.to_owned(), words))
    .into()
}

fn file(parts: &[(String, String)]) -> Vec<u8> {
    let parts: Vec<(&str, &str)> = { parts.iter() }
        .map(|(path, words)| (path.as_str(), words.as_str()))
        .collect();
    made(&parts)
}

fn document(body: &str) -> Document {
    Document::open(&file(&parts(body))).expect("it opens")
}

fn with<T>(document: &Document, page: usize, then: impl FnOnce(&Laid<'_>) -> T) -> T {
    document.laid_out(page, then).expect("it is laid out")
}

fn sizes(document: &Document) -> (Vec<[f32; 2]>, usize) {
    with(document, 0, |laid| {
        let (sizes, total) = laid.sizes();
        (sizes, total)
    })
}

fn lines(document: &Document, page: usize) -> Vec<Line> {
    with(document, page, |laid| laid.lines(page)).expect("the lines")
}

fn words(lines: &[Line]) -> String {
    lines.iter().map(|line| line.text.as_str()).collect()
}

fn draw(document: &Document, page: usize, scale: f32) -> Option<Picture> {
    with(document, page, |laid| laid.draw(page, scale))
}

fn refused(bytes: &[u8]) -> Refused {
    Document::open(bytes).err().expect("it is refused")
}

#[test]
fn a_document_is_laid_out_and_drawn_page_by_page() {
    let body = [
        &plain("The lamps of the harbour"),
        &format!("<w:p><w:pPr>{}</w:pPr></w:p>", section(12_240, 15_840)),
        &plain("The page of the map lies across."),
        &section(15_840, 12_240),
    ]
    .map(String::as_str)
    .concat();
    let document = document(&body);
    assert!(!document.is_cut());
    let (sizes, total) = sizes(&document);
    assert_eq!(sizes, [[816.0, 1056.0], [1056.0, 816.0]]);
    assert_eq!(total, 2);
    let drawn = draw(&document, 0, 1.0).expect("a picture");
    assert_eq!((drawn.width, drawn.height), (816, 1056));
    assert!(ink(&drawn) > 200, "{}", ink(&drawn));
    assert_eq!(drawn.rgba[..4], [255; 4]);
    let sharp = draw(&document, 1, 2.0).expect("a sharp one");
    assert_eq!((sharp.width, sharp.height), (2_112, 1_632));
    assert_eq!(draw(&document, 2, 1.0), None);
    assert_eq!(with(&document, 0, |laid| laid.lines(2)), None);
}

#[test]
fn the_words_of_a_page_are_where_they_are_drawn() {
    let long = "The lamp is lit at dusk and put out at dawn. ".repeat(6);
    let document = document(&[plain("Oil here"), plain(&long), plain("end")].concat());
    let lines = lines(&document, 0);
    for line in &lines {
        let characters = line.text.trim_end_matches('\n').chars().count();
        assert_eq!(line.xs.len(), characters + 1, "{line:?}");
        assert!(line.xs.is_sorted() && line.top < line.bottom, "{line:?}");
    }
    assert!(lines.len() > 4, "{lines:?}");
    // A long paragraph is one line when it is copied.
    let copied = words(&lines);
    let copied: Vec<&str> = copied.lines().map(str::trim_end).collect();
    assert_eq!(copied, ["Oil here", long.trim_end(), "end"]);
    // Nothing is drawn before it, and something in it.
    let drawn = draw(&document, 0, 1.0).expect("a picture");
    let is_dark = |y: f32| {
        let from = y as usize * 816 * 4;
        let row = drawn.rgba[from..from + 816 * 4].as_chunks::<4>().0;
        row.iter().any(|pixel| pixel[0] < 100)
    };
    let first = &lines[0];
    assert!(!is_dark(first.top - 3.0), "{first:?}");
    let middle = f32::midpoint(first.top, first.bottom);
    assert!(is_dark(middle), "{first:?}");
}

#[test]
fn words_that_stand_apart_are_copied_apart() {
    let tab =
        r#"<w:p><w:r><w:t>Barrels</w:t></w:r><w:r><w:tab/></w:r><w:r><w:t>12</w:t></w:r></w:p>"#;
    let cell = |words: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{}</w:tc>"#,
            plain(words)
        )
    };
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>"#,
        cell("Lamp"),
        cell("Lit")
    );
    let document = document(&[tab, &table, &plain("end")].concat());
    let lines = lines(&document, 0);
    assert_eq!(words(&lines), "Barrels\t12\nLamp\nLit\nend\n", "{lines:?}");
}

#[test]
fn words_from_right_to_left_are_in_the_order_they_are_read() {
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let document = document(&paragraph("<w:bidi/>", "<w:rtl/>", hebrew));
    let lines = lines(&document, 0);
    assert_eq!(words(&lines), format!("{hebrew}\n"));
    for line in &lines {
        let letters = line.text.trim_end_matches('\n').chars().count();
        assert_eq!(line.xs.len(), letters + 1, "{line:?}");
        assert!(line.xs.iter().rev().is_sorted(), "{line:?}");
    }
    let [first, last] = [lines.first(), lines.last()].map(|line| line.expect("a line"));
    assert!(first.xs[0] > last.xs[last.xs.len() - 1], "{lines:?}");
}

/// A font that no computer has.
#[test]
fn words_in_an_unknown_font_are_drawn_all_the_same() {
    let letters = r#"<w:rFonts w:ascii="Lighthouse Of Nowhere" w:hAnsi="Lighthouse Of Nowhere"/><w:b/><w:i/><w:sz w:val="48"/>"#;
    let document = document(&paragraph("", letters, "The lamp is lit"));
    assert!(ink(&draw(&document, 0, 1.0).expect("a picture")) > 200);
}

/// What a picture is linked to is never asked for, and one that is in the file is drawn.
#[test]
fn a_picture_of_the_file_is_drawn_and_a_linked_one_left_out() {
    let picture = r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="2857500" cy="2857500"/><wp:docPr id="1" name="Lamp"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="1" name="Lamp"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="p"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2857500" cy="2857500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let relation = |target: &str| {
        (
            "word/_rels/document.xml.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="p" Type="{RELATIONS}/image" {target}/></Relationships>"#
            ),
        )
    };
    let mut inside = parts(picture);
    inside.push(relation(r#"Target="media/lamp.svg""#));
    inside.push((
        "word/media/lamp.svg".to_owned(),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#
            .to_owned(),
    ));
    let document = Document::open(&file(&inside)).expect("it opens");
    let drawn = draw(&document, 0, 1.0).expect("a picture");
    assert!(ink(&drawn) > 80_000, "{}", ink(&drawn));

    let mut linked = parts(&picture.replace("r:embed", "r:link"));
    linked.push(relation(
        r#"Target="http://127.0.0.1:1/lamp.svg" TargetMode="External""#,
    ));
    let document = Document::open(&file(&linked)).expect("it opens");
    assert!(draw(&document, 0, 1.0).is_some_and(|drawn| ink(&drawn) < 20_000));
}

#[test]
fn a_file_that_is_no_document_or_too_much_is_refused() {
    assert_eq!(refused(b"PK\x03\x04 nothing"), Refused::Damaged);
    assert_eq!(
        refused(&made(&[("xl/workbook.xml", "<a/>")])),
        Refused::Other
    );
    let mut locked = vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
    locked.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(refused(&locked), Refused::Locked);
    let without = made(&[("word/document.xml", "<w:document/>")]);
    assert_eq!(refused(&without), Refused::NoBody);

    let beside = |path: &str, words: &str| {
        let mut parts = parts(&plain("The lamp"));
        parts.push((path.to_owned(), words.to_owned()));
        refused(&file(&parts))
    };
    let deep = format!("{}{}", "<x>".repeat(100), "</x>".repeat(100));
    assert_eq!(beside("word/styles.xml", &deep), Refused::TooDeep);
    for path in ["word/styles.xml", "word/styles.XML"] {
        assert_eq!(beside(path, "<!DOCTYPE a><a/>"), Refused::Declarations);
    }
    let many = format!("<a>{}</a>", "<b/>".repeat(1_000_001));
    assert_eq!(beside("word/styles.xml", &many), Refused::TooMuchMarkup);
    // One paragraph that is too long cannot be shown in part.
    let long = plain(&"la ".repeat(50_000));
    assert_eq!(refused(&file(&parts(&long))), Refused::TooMuchMarkup);
}

/// Of a document that is too long the beginning is shown, on pages of its own size.
#[test]
fn the_end_of_a_long_document_is_left_out() {
    let mut body = plain("The first lamp");
    let _ = write!(
        body,
        "<w:p><w:pPr>{}</w:pPr></w:p>",
        section(12_240, 15_840)
    );
    body.push_str(&plain("The second lamp"));
    body.push_str(&plain(&"la ".repeat(50_000)));
    body.push_str(&plain("The last lamp"));
    body.push_str(&section(15_840, 12_240));
    let mut parts = parts(&body);
    for mark in ["", "\u{feff}"] {
        parts[2].1.insert_str(0, mark);
        let document = Document::open(&file(&parts)).expect("it opens");
        assert!(document.is_cut());
        let (sizes, _) = sizes(&document);
        assert_eq!(sizes, [[816.0, 1056.0], [1056.0, 816.0]]);
        assert_eq!(words(&lines(&document, 1)), "The second lamp\n");
    }
}

/// The page of a text may be said before it, by its last paragraph.
#[test]
fn the_page_of_what_is_left_out_is_that_of_its_own_section() {
    let long = "la ".repeat(50_000);
    let across = section(15_840, 12_240);
    let first = plain("The first lamp");
    let last = format!("{}{}", plain("The last lamp"), section(12_240, 15_840));
    let empty = format!("{}<w:sectPr/>{}", plain(&long), section(15_840, 12_240));
    // Each letter is written as a sign.
    let signs = plain(&"&#97;".repeat(30_000));
    for (body, size) in [
        (paragraph(&across, "", &long) + &last, [1056.0, 816.0]),
        (empty, [816.0, 1056.0]),
        (signs + &across, [1056.0, 816.0]),
    ] {
        let document = document(&format!("{first}{body}"));
        assert!(document.is_cut());
        assert_eq!(sizes(&document), (vec![size], 1));
        assert_eq!(words(&lines(&document, 0)), "The first lamp\n");
    }
}

/// The engine would read the text of another part, which is not looked at.
#[test]
fn a_document_whose_text_is_elsewhere_is_refused() {
    for target in ["word/other.xml", "word/other.bin"] {
        let mut parts = parts(&plain("The lamp"));
        parts[1].1 = parts[1].1.replace("word/document.xml", target);
        parts.push((target.to_owned(), parts[2].1.clone()));
        assert_eq!(refused(&file(&parts)), Refused::Elsewhere);
    }
    let mut parts = parts(&plain("The lamp"));
    parts[1].1 = parts[1]
        .1
        .replace("word/document.xml", "/word/document.xml");
    let strict = "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";
    let usual = format!("{RELATIONS}/officeDocument");
    let mut others = parts.clone();
    others[1].1 = parts[1].1.replace(&usual, strict);
    assert!(Document::open(&file(&others)).is_ok());
    let coded = usual.replace("Document", "&#68;ocument");
    others[1].1 = parts[1]
        .1
        .replace(&usual, &coded)
        .replace("/word/document.xml", "a.bin");
    assert_eq!(refused(&file(&others)), Refused::Elsewhere);
    // Data beside the text, in UTF-16.
    let data = format!("<\0a\0>\0{}", "<\0b\0/\0>\0".repeat(200));
    parts.push(("customXml/item1.xml".to_owned(), data));
    assert!(Document::open(&file(&parts)).is_ok());
}

/// The engine reads a part as its first line says: what is looked at is what it gets.
#[test]
fn a_part_in_other_signs_than_it_seems_is_looked_at_all_the_same() {
    let wide =
        |words: &str| -> Vec<u8> { words.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let bytes_of = |parts: Vec<(String, Vec<u8>)>| ooxml_opc::rezip_parts(&parts).expect("a file");
    let raw = |body: &str| -> Vec<(String, Vec<u8>)> {
        { parts(body).into_iter() }
            .map(|(path, words)| (path, words.into_bytes()))
            .collect()
    };
    // A document that is wholly in UTF-16 is read.
    let mut good = raw(&plain("The lamp"));
    let text = String::from_utf8(good[2].1.clone()).expect("words");
    good[2].1 = [b"\xff\xfe".to_vec(), wide(&text)].concat();
    let document = Document::open(&bytes_of(good)).expect("it opens");
    assert!(!document.is_cut());
    assert_eq!(words(&lines(&document, 0)), "The lamp\n");

    // The mark of UTF-16 before what is none.
    let deep = format!("{}{}", "<x>".repeat(100), "</x>".repeat(100));
    let mut false_mark = raw(&plain("The lamp"));
    let part = format!(r#"<?xml version="1.0" encoding="utf-8"?>{deep}"#);
    false_mark.push((
        "word/styles.xml".to_owned(),
        [b"\xff\xfe", part.as_bytes()].concat(),
    ));
    // It has no tags for the engine either.
    let shown = Document::open(&bytes_of(false_mark));
    assert!(shown.is_ok() || shown.is_err_and(|why| why == Refused::Damaged));

    // A place that is hidden by what the first line says is not gone to.
    let mut hidden = raw(&plain("The lamp"));
    let part = [
        br#"<?xml version="1.0" encoding="utf-16le"?><"#.to_vec(),
        wide("Relationships"),
        b"><".to_vec(),
        wide("Relationship"),
        b" ".to_vec(),
        wide("Id"),
        b"=\"".to_vec(),
        wide("r1"),
        b"\" ".to_vec(),
        wide("Type"),
        b"=\"".to_vec(),
        wide(&format!("{RELATIONS}/officeDocument")),
        b"\" ".to_vec(),
        wide("Target"),
        b"=\"".to_vec(),
        wide("word/other.bin"),
        b"\"/></".to_vec(),
        wide("Relationships"),
        b">".to_vec(),
    ];
    hidden[1].1 = part.concat();
    let other = String::from_utf8(hidden[2].1.clone()).expect("words");
    let other = other.replace("The lamp", "Another");
    hidden.push(("word/other.bin".to_owned(), other.into_bytes()));
    if let Ok(shown) = Document::open(&bytes_of(hidden)) {
        assert_eq!(words(&lines(&shown, 0)), "The lamp\n");
    }
}

/// However a good file is written, its pages are the same.
#[test]
fn a_document_in_any_usual_signs_gives_the_same_pages() {
    let body = format!(
        "{}{NEXT_PAGE}{}{}",
        plain("Caf\u{e9} \u{2013} the lamp \u{1f6e2}"),
        plain("The second page"),
        section(12_240, 15_840)
    );
    let text = parts(&body)[2].1.clone();
    let with_first_line = |encoding: &str| {
        format!(r#"<?xml version="1.0" encoding="{encoding}" standalone="yes"?>{text}"#)
    };
    let little =
        |words: &str| -> Vec<u8> { words.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let big =
        |words: &str| -> Vec<u8> { words.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let marked = |mark: &[u8], part: Vec<u8>| [mark.to_vec(), part].concat();
    let in_utf16 = with_first_line("UTF-16");
    let seen = |part: Vec<u8>| {
        let mut parts: Vec<(String, Vec<u8>)> = { parts(&body).into_iter() }
            .map(|(path, words)| (path, words.into_bytes()))
            .collect();
        parts[2].1 = part;
        let file = ooxml_opc::rezip_parts(&parts).expect("a file");
        let document = Document::open(&file).expect("it opens");
        assert!(!document.is_cut());
        (
            sizes(&document),
            lines(&document, 0),
            lines(&document, 1),
            draw(&document, 0, 1.0),
        )
    };
    let usual = seen(with_first_line("UTF-8").into_bytes());
    assert_eq!(usual.0, (vec![[816.0, 1056.0]; 2], 2));
    assert_eq!(
        words(&usual.1).trim_end(),
        "Caf\u{e9} \u{2013} the lamp \u{1f6e2}"
    );
    assert_eq!(words(&usual.2), "The second page\n");
    for (name, part) in [
        ("no first line", text.clone().into_bytes()),
        ("utf-8", with_first_line("utf-8").into_bytes()),
        ("UTF8", with_first_line("UTF8").into_bytes()),
        (
            "a UTF-8 mark",
            marked(b"\xef\xbb\xbf", with_first_line("UTF-8").into_bytes()),
        ),
        ("UTF-16", marked(b"\xff\xfe", little(&in_utf16))),
        ("UTF-16 without a mark", little(&in_utf16)),
        ("big UTF-16", marked(b"\xfe\xff", big(&in_utf16))),
        ("big UTF-16 without a mark", big(&in_utf16)),
    ] {
        assert!(seen(part) == usual, "{name}");
    }
}

#[test]
fn a_second_body_and_a_part_under_another_name_are_no_way_around() {
    let whole = |text: &str| {
        let mut parts = parts("");
        parts[2].1 =
            format!(r#"<w:document xmlns:w="{WORDS}" xmlns:a="urn:a">{text}</w:document>"#);
        refused(&file(&parts))
    };
    let body = format!("<w:body>{}</w:body>", plain("The lamp"));
    for other in ["<a:body/>", "<a:body></a:body>"] {
        assert_eq!(whole(&format!("{other}{body}")), Refused::Damaged);
        assert_eq!(whole(&format!("{body}{other}")), Refused::Damaged);
    }
    assert_eq!(
        whole(&format!(
            "{body}<?xml version=\"1.0\" encoding=\"utf-16\"?>"
        )),
        Refused::Damaged
    );
    let mut parts = parts(&plain("The lamp"));
    let deep = format!("<w:hdr>{}{}</w:hdr>", "<x>".repeat(100), "</x>".repeat(100));
    parts.push(("word/header1.bin".to_owned(), deep));
    assert_eq!(refused(&file(&parts)), Refused::TooDeep);
}

/// Only pages around the one that is asked for are held.
#[test]
fn a_document_of_many_pages_is_read_at_its_end_too() {
    let count = MAX_PAGES + 20;
    let body: String = (1..=count)
        .map(|page| format!("{}{NEXT_PAGE}", plain(&format!("Lamp {page}"))))
        .collect();
    let document = document(&body);
    let (sizes, total) = sizes(&document);
    assert_eq!(sizes.len(), MAX_PAGES);
    assert!(total >= count, "{total}");
    let last = MAX_PAGES - 1;
    assert!(with(&document, 0, |laid| laid.has(1) && !laid.has(last)));
    assert!(with(&document, last, |laid| laid.has(last) && !laid.has(0)));
    let shown = words(&lines(&document, last));
    assert!(shown.starts_with("Lamp "), "{shown}");
    assert!(ink(&draw(&document, last, 1.0).expect("a picture")) > 20);
}
