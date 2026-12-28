//! Presentations.

use std::fmt::Write as _;

use talia_native_office::slides::{Deck, MAX_SLIDES, Slide};
use talia_native_office::{Refused, made};

use crate::ink;

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const SLIDES: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml";
/// A thousandth of a slide's width of 960 points.
const UNIT: u32 = 9_144;

/// A box of text: where it begins, how it is turned, in sixty thousandths, and its paragraphs.
fn words(at: [u32; 2], turned: u32, paragraphs: &[&str]) -> String {
    let paragraphs: String = { paragraphs.iter() }
        .map(|words| format!(r#"<a:p><a:r><a:rPr sz="2400"/><a:t>{words}</a:t></a:r></a:p>"#))
        .collect();
    let [x, y] = at.map(|at| at * UNIT);
    let (width, height) = (400 * UNIT, 100 * UNIT);
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="Text"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm rot="{turned}"><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr lIns="0" tIns="0"/><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#,
        2 + x + y
    )
}

/// The parts of a presentation: of each slide what it holds, whether it is hidden, and its notes.
fn parts(slides: &[(&str, bool, &str)]) -> Vec<(String, String)> {
    let (mut list, mut relations, mut types) = (String::new(), String::new(), String::new());
    let mut parts = Vec::new();
    for (index, (shapes, is_hidden, notes)) in slides.iter().enumerate() {
        let number = index + 1;
        let _ = write!(list, r#"<p:sldId id="{}" r:id="r{number}"/>"#, 255 + number);
        let _ = write!(
            relations,
            r#"<Relationship Id="r{number}" Type="{RELATIONS}/slide" Target="slides/slide{number}.xml"/>"#
        );
        let _ = write!(
            types,
            r#"<Override PartName="/ppt/slides/slide{number}.xml" ContentType="{TYPE}.slide+xml"/>"#
        );
        let tree = |shapes: &str| {
            format!(
                r#"<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld>"#
            )
        };
        let show = if *is_hidden { r#" show="0""# } else { "" };
        parts.push((
            format!("ppt/slides/slide{number}.xml"),
            format!(
                r#"<p:sld xmlns:p="{SLIDES}" xmlns:a="{DRAWING}" xmlns:r="{RELATIONS}"{show}>{}</p:sld>"#,
                tree(shapes)
            ),
        ));
        if !notes.is_empty() {
            let _ = write!(
                types,
                r#"<Override PartName="/ppt/notesSlides/notesSlide{number}.xml" ContentType="{TYPE}.notesSlide+xml"/>"#
            );
            let shape = format!(
                r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{notes}</a:t></a:r></a:p></p:txBody></p:sp>"#
            );
            parts.push((
                format!("ppt/notesSlides/notesSlide{number}.xml"),
                format!(
                    r#"<p:notes xmlns:p="{SLIDES}" xmlns:a="{DRAWING}">{}</p:notes>"#,
                    tree(&shape)
                ),
            ));
            parts.push((
                format!("ppt/slides/_rels/slide{number}.xml.rels"),
                format!(
                    r#"<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="n" Type="{RELATIONS}/notesSlide" Target="../notesSlides/notesSlide{number}.xml"/></Relationships>"#
                ),
            ));
        }
    }
    parts.extend([
        (
            "[Content_Types].xml".to_owned(),
            format!(
                r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/ppt/presentation.xml" ContentType="{TYPE}.presentation.main+xml"/>{types}</Types>"#
            ),
        ),
        (
            "_rels/.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="r1" Type="{RELATIONS}/officeDocument" Target="ppt/presentation.xml"/></Relationships>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels".to_owned(),
            format!(r#"<Relationships xmlns="{PACKAGE}/relationships">{relations}</Relationships>"#),
        ),
        (
            "ppt/presentation.xml".to_owned(),
            format!(
                r#"<p:presentation xmlns:p="{SLIDES}" xmlns:r="{RELATIONS}"><p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx="{}" cy="{}"/></p:presentation>"#,
                1_000 * UNIT,
                500 * UNIT
            ),
        ),
    ]);
    parts
}

fn file(parts: &[(String, String)]) -> Vec<u8> {
    let parts: Vec<(&str, &str)> = { parts.iter() }
        .map(|(path, words)| (path.as_str(), words.as_str()))
        .collect();
    made(&parts)
}

fn deck(slides: &[(&str, bool, &str)]) -> Deck {
    Deck::open(&file(&parts(slides))).expect("it opens")
}

fn refused(bytes: &[u8]) -> Refused {
    match Deck::open(bytes) {
        Ok(_) => panic!("it opened"),
        Err(why) => why,
    }
}

#[test]
fn a_presentation_says_its_slides_and_draws_them() {
    let first = words([100, 100], 0, &["The lamp is lit at dusk"]);
    let deck = deck(&[
        (&first, false, ""),
        ("", true, "Speak of the horn &amp; the fog."),
    ]);
    assert_eq!(deck.size(), [960.0, 480.0]);
    let second = Slide {
        is_hidden: true,
        notes: "Speak of the horn & the fog.".to_owned(),
    };
    assert_eq!(deck.slides(), [Slide::default(), second]);
    let drawn = deck.draw(0, 1.0).expect("a picture");
    assert_eq!((drawn.width, drawn.height), (960, 480));
    assert!(ink(&drawn) > 200, "{}", ink(&drawn));
    let sharp = deck.draw(0, 2.0).expect("a sharp one");
    assert_eq!((sharp.width, sharp.height), (1_920, 960));
    let empty = deck.draw(1, 1.0).expect("an empty one");
    assert_eq!(ink(&empty), 0);
    assert_eq!(empty.rgba[..4], [255; 4]);
    assert_eq!(deck.draw(2, 1.0), None);
    assert_eq!(deck.lines(2), None);
}

#[test]
fn the_words_of_a_slide_are_where_they_are_drawn() {
    let long = "The lamp is lit at dusk and put out at dawn. ".repeat(3);
    let shapes = words([100, 100], 0, &["Oil \u{1f6e2} here", &long, "end"]);
    let deck = deck(&[(&shapes, false, "")]);
    let lines = deck.lines(0).expect("the lines");
    for line in &lines {
        let characters = line.text.trim_end_matches('\n').chars().count();
        assert_eq!(line.xs.len(), characters + 1, "{line:?}");
        assert!(line.xs.is_sorted() && line.top < line.bottom, "{line:?}");
    }
    assert!(lines.len() > 4, "{lines:?}");
    let all: String = lines.iter().map(|line| line.text.as_str()).collect();
    // A long paragraph is one line when it is copied.
    let copied: Vec<&str> = all.lines().map(str::trim_end).collect();
    assert_eq!(copied, ["Oil \u{1f6e2} here", long.trim_end(), "end"]);
    let first = &lines[0];
    assert!((first.xs[0] - 96.0).abs() < 2.0, "{first:?}");
    // Nothing is drawn before it, and something in it.
    let drawn = deck.draw(0, 1.0).expect("a picture");
    let row = |y: f32| {
        let from = y as usize * 960 * 4;
        drawn.rgba[from..from + 960 * 4].as_chunks::<4>().0.iter()
    };
    let is_dark = |y: f32| row(y).any(|pixel| pixel[0] < 100);
    assert!(!is_dark(first.top - 3.0));
    let middle = f32::midpoint(first.top, first.bottom);
    assert!((-4..=4_i8).any(|by| is_dark(middle + f32::from(by))));
}

#[test]
fn turned_words_have_the_box_around_them() {
    let shapes = words([300, 200], 5_400_000, &["Down the stairs"]);
    let lines = deck(&[(&shapes, false, "")]).lines(0).expect("the lines");
    let [line] = lines.as_slice() else {
        panic!("{lines:?}");
    };
    assert_eq!(line.text, "Down the stairs\n");
    let wide = line.xs.last().expect("an end") - line.xs[0];
    assert!(line.bottom - line.top > 2.0 * wide, "{line:?}");
}

#[test]
fn the_cells_of_a_table_are_words_too() {
    let cell = |words: &str| {
        format!(
            r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{words}</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>"#
        )
    };
    let table = format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="4" name="Table"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="914400" y="914400"/><a:ext cx="4000000" cy="400000"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid><a:gridCol w="2000000"/><a:gridCol w="2000000"/></a:tblGrid><a:tr h="400000">{}{}</a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        cell("Barrel"),
        cell("Litres")
    );
    let lines = deck(&[(&table, false, "")]).lines(0).expect("the lines");
    let words: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(words, ["Barrel\n", "Litres\n"]);
    assert!(lines[0].xs[0] < lines[1].xs[0]);
}

/// A font that no computer has.
#[test]
fn words_in_an_unknown_font_are_drawn_all_the_same() {
    let shape = words([100, 100], 0, &["The lamp is lit"]).replace(
        r#"<a:rPr sz="2400"/>"#,
        r#"<a:rPr sz="2400" b="1" i="1"><a:latin typeface="Lighthouse Of Nowhere"/></a:rPr>"#,
    );
    let deck = deck(&[(&shape, false, "")]);
    assert!(ink(&deck.draw(0, 1.0).expect("a picture")) > 200);
}

/// What a picture is linked to is never asked for, and one that is in the file is drawn.
#[test]
fn a_picture_of_the_file_is_drawn_and_a_linked_one_left_out() {
    let picture = r#"<p:pic><p:nvPicPr><p:cNvPr id="4" name="Lamp"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="p"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="4572000" cy="4572000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#;
    let relation = |target: &str| {
        (
            "ppt/slides/_rels/slide1.xml.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="p" Type="{RELATIONS}/image" {target}/></Relationships>"#
            ),
        )
    };
    let mut inside = parts(&[(picture, false, "")]);
    inside.push(relation(r#"Target="../media/lamp.svg""#));
    inside.push((
        "ppt/media/lamp.svg".to_owned(),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#
            .to_owned(),
    ));
    let deck = Deck::open(&file(&inside)).expect("it opens");
    let drawn = deck.draw(0, 1.0).expect("a picture");
    assert!(ink(&drawn) > 200_000, "{}", ink(&drawn));

    let mut linked = parts(&[(&picture.replace("r:embed", "r:link"), false, "")]);
    linked.push(relation(
        r#"Target="http://127.0.0.1:1/lamp.svg" TargetMode="External""#,
    ));
    let deck = Deck::open(&file(&linked)).expect("it opens");
    assert!(deck.draw(0, 1.0).is_some_and(|drawn| ink(&drawn) < 20_000));
}

#[test]
fn a_file_that_is_no_presentation_or_too_much_is_refused() {
    assert_eq!(refused(b"PK\x03\x04 nothing"), Refused::Damaged);
    assert_eq!(
        refused(&made(&[("xl/workbook.xml", "<a/>")])),
        Refused::Other
    );
    let mut locked = vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
    locked.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(refused(&locked), Refused::Locked);
    assert_eq!(refused(&file(&parts(&[]))), Refused::NoSlides);
    let many = vec![("", false, ""); MAX_SLIDES + 1];
    assert_eq!(refused(&file(&parts(&many))), Refused::NoSlides);

    let slide = |words: &str| {
        let mut parts = parts(&[("", false, "")]);
        parts.push(("ppt/slides/slide2.xml".to_owned(), words.to_owned()));
        refused(&file(&parts))
    };
    let deep = format!("{}{}", "<x>".repeat(300), "</x>".repeat(300));
    assert_eq!(slide(&deep), Refused::TooLarge);
    assert_eq!(slide("<!DOCTYPE a><a/>"), Refused::Declarations);
    let mut loud = parts(&[("", false, "")]);
    loud.push((
        "ppt/slides/slide2.XML".to_owned(),
        "<!DOCTYPE a><a/>".to_owned(),
    ));
    assert_eq!(refused(&file(&loud)), Refused::Declarations);
    let mut long = String::from("<a>");
    for number in 0..1_000_000_u32 {
        let _ = write!(long, "{:09}", number.wrapping_mul(2_654_435_761));
    }
    long.push_str("</a>");
    assert_eq!(slide(&long), Refused::TooLarge);
}

#[test]
fn long_notes_are_cut() {
    let notes = "la ".repeat(5_000);
    let deck = deck(&[("", false, &notes)]);
    let shown = &deck.slides()[0].notes;
    assert_eq!(shown.chars().count(), 10_001);
    assert!(shown.ends_with('\u{2026}'));
}

#[test]
fn the_notes_of_all_slides_together_are_cut_too() {
    let notes = "la ".repeat(3_000);
    let deck = deck(&vec![("", false, notes.as_str()); 60]);
    let long = |slide: &Slide| slide.notes.chars().count();
    assert_eq!(long(&deck.slides()[0]), 8_999);
    let all: usize = deck.slides().iter().map(long).sum();
    assert!(all <= 200_060, "{all}");
    assert_eq!(deck.slides()[59].notes, "\u{2026}");
}
