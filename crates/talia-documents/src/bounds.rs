//! What a small hostile file can make a parse hold.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::parse::{Context, WordStyles, xml};
use crate::stop::{Cancel, Stop};
use crate::word::{self, NotePart, Visibility};
use crate::xml::tree::{Child, Held, ROOT, Tree};
use crate::{Error, Format, extract};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

fn parse(format: Format, source: &str) -> Result<Tree, Stop> {
    let cancel = Cancel::default();
    xml(source, &mut Context::new(format, &cancel))
}

fn descriptions(tree: &Tree) -> Vec<&Arc<str>> {
    tree.nodes()
        .iter()
        .filter_map(|node| node.image_description.as_ref())
        .collect()
}

#[test]
fn a_description_is_stored_once_however_many_pictures_show_it() {
    let long = "a".repeat(100_000);
    let pictures = "<pic:pic/>".repeat(1_000);
    let source = format!(
        r#"<w:p xmlns:w="{W}" xmlns:wp="{WP}" xmlns:pic="{PIC}"><w:drawing><wp:inline><wp:docPr descr="{long}"/><graphic><graphicData>{pictures}</graphicData></graphic></wp:inline></w:drawing></w:p>"#
    );
    let tree = parse(Format::Docx, &source).expect("parsed");
    let shown = descriptions(&tree);
    assert_eq!(shown.len(), 1_000);
    assert!(shown.iter().all(|it| Arc::ptr_eq(it, shown[0])));
}

#[test]
fn the_default_style_is_named_once_however_many_paragraphs_take_it() {
    let long = "s".repeat(100_000);
    let styles = format!(
        r#"<w:styles xmlns:w="{W}"><w:style w:type="paragraph" w:default="1" w:styleId="{long}"><w:rPr><w:vanish/></w:rPr></w:style></w:styles>"#
    );
    let cancel = Cancel::default();
    let mut context = Context {
        word_styles: WordStyles::Definitions,
        ..Context::new(Format::Docx, &cancel)
    };
    let styles = xml(&styles, &mut context).expect("parsed");
    let mut visibility = Visibility::new(&styles)
        .expect("read")
        .expect("a style hides");
    let paragraphs = "<w:p><w:r/></w:p>".repeat(1_000);
    let document = format!(r#"<w:body xmlns:w="{W}">{paragraphs}</w:body>"#);
    let mut context = Context {
        word_styles: WordStyles::Visibility(&mut visibility),
        ..Context::new(Format::Docx, &cancel)
    };
    xml(&document, &mut context).expect("parsed");
    let names = visibility.named_paragraphs();
    assert_eq!(names.len(), 1_000);
    assert!(names.iter().all(|it| Arc::ptr_eq(it, names[0])));
}

#[test]
fn a_note_of_repeated_cells_stops_at_the_budget() {
    // A paragraph holding a table of ten thousand rows of 512 cells, each
    // with a picture: a few hundred bytes of input.
    let source = r#"<footnote><p><tbl><tr number-rows-repeated="10000"><tc number-columns-repeated="512"><p><pic/></p></tc></tr></tbl></p></footnote>"#;
    let mut tree = parse(Format::Docx, source).expect("parsed");
    // The table is what a floating box holds, so the paragraph walks into it.
    let outer = tree.all(ROOT, &["p"], &[]).expect("searched")[0];
    let table = tree.all(ROOT, &["tbl"], &[]).expect("searched")[0];
    let holder = tree.push(crate::xml::tree::Node {
        name: "txbxContent".to_owned(),
        children: vec![Child::Node(table)],
        ..Default::default()
    });
    tree.node_mut(outer).children = vec![Child::Node(holder)];
    let picture = tree.all(table, &["pic"], &[]).expect("searched")[0];
    tree.node_mut(picture).image_description = Some("x".repeat(1_000).into());
    let note = tree.all(ROOT, &["footnote"], &[]).expect("searched")[0];

    let mut budget = word::NOTES_BUDGET;
    let mut body = Vec::new();
    let result = word::note_body(&tree, note, &mut budget, &mut body);
    assert_eq!(result, Err(Stop::Truncated));
    let held: usize = body
        .iter()
        .map(|part| match part {
            NotePart::Text(text) => text.len(),
            NotePart::Picture(_) => 512,
        })
        .sum();
    assert!(body.len() > 1_000, "{}", body.len());
    assert!(held <= word::NOTES_BUDGET, "{held}");
}

fn stored(tree: &Tree) -> usize {
    tree.nodes()
        .iter()
        .map(|node| {
            node.attrs.len()
                + node
                    .children
                    .iter()
                    .filter(|child| matches!(child, Child::Text(_)))
                    .count()
        })
        .sum()
}

#[test]
fn attributes_and_runs_of_text_are_bounded() {
    let attributes = (0..23).fold(String::new(), |mut all, n| {
        let _ = write!(all, r#" a:x{n}="1""#);
        all
    });
    let many = format!("<r>{}</r>", format!("<e{attributes}/>").repeat(30_000));
    let pieces = format!("<r>{}</r>", "<![CDATA[x]]>".repeat(1_100_000));
    for source in [&many, &pieces] {
        assert_eq!(parse(Format::Xlsx, source).err(), Some(Stop::NodeLimit));
        let cancel = Cancel::default();
        let mut context = Context {
            partial: true,
            ..Context::new(Format::Xlsx, &cancel)
        };
        let tree = xml(source, &mut context).expect("what was read stays");
        assert!(tree.node(ROOT).truncated);
        assert!(stored(&tree) <= 1_000_000, "{}", stored(&tree));
    }
    let one = (0..100_001).fold(String::from("<r"), |mut all, n| {
        let _ = write!(all, r#" x{n}="""#);
        all
    }) + "/>";
    assert_eq!(parse(Format::Xlsx, &one).err(), Some(Stop::NodeLimit));
}

#[test]
fn columns_share_a_style_and_slides_a_title() {
    let long = "s".repeat(100_000);
    let source =
        format!(r#"<worksheet><cols><col min="1" max="512" style="{long}"/></cols></worksheet>"#);
    let sheet = parse(Format::Xlsx, &source).expect("parsed");
    let styles = crate::xlsx::column_styles(&sheet).expect("read");
    let first = styles[0].as_ref().expect("styled");
    assert!(styles.iter().flatten().all(|it| Arc::ptr_eq(it, first)));
    assert_eq!(styles.iter().flatten().count(), 512);
}

#[test]
fn what_rich_text_defines_is_bounded() {
    let styles = (0..100_001).fold(String::from(r"{\rtf1{\stylesheet"), |mut all, n| {
        let _ = write!(all, r"\cs{n}");
        all
    }) + "}kept}";
    let fonts = (0..100_001).fold(String::from(r"{\rtf1{\fonttbl"), |mut all, n| {
        let _ = write!(all, r"\f{n}\fcharset2");
        all
    }) + "}kept}";
    for source in [styles, fonts] {
        let found = extract(source.as_bytes(), Format::Rtf, &Cancel::default());
        let text = found.expect("a notice");
        assert!(text.contains("truncated"), "{text}");
    }
    let nothing = extract(b"{\\rtf1 }", Format::Rtf, &Cancel::default());
    assert_eq!(nothing, Err(Error::NoText));
}

/// A stored (uncompressed) archive of these parts.
fn archive(parts: &[(&str, &str)]) -> Vec<u8> {
    fn number(out: &mut Vec<u8>, value: usize, bytes: usize) {
        out.extend(&(value as u64).to_le_bytes()[..bytes]);
    }
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, content) in parts {
        let mut crc = flate2::Crc::new();
        crc.update(content.as_bytes());
        let offset = out.len();
        out.extend(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
        directory.extend(b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\0\0");
        for target in [&mut out, &mut directory] {
            number(target, crc.sum() as usize, 4);
            number(target, content.len(), 4);
            number(target, content.len(), 4);
            number(target, name.len(), 2);
        }
        number(&mut out, 0, 2);
        out.extend(name.as_bytes());
        out.extend(content.as_bytes());
        directory.extend([0; 12]);
        number(&mut directory, offset, 4);
        directory.extend(name.as_bytes());
    }
    let (start, length) = (out.len(), directory.len());
    out.extend(directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    number(&mut out, parts.len(), 2);
    number(&mut out, parts.len(), 2);
    number(&mut out, length, 4);
    number(&mut out, start, 4);
    number(&mut out, 0, 2);
    out
}

/// A workbook of `sheets` sheets, each naming the same missing part.
fn sheets_without_a_part(sheets: usize, target: &str) -> Vec<u8> {
    let named = r#"<sheet name="s" id="r1"/>"#.repeat(sheets);
    let workbook = format!("<workbook><sheets>{named}</sheets></workbook>");
    let relations =
        format!(r#"<Relationships><Relationship Id="r1" Target="{target}"/></Relationships>"#);
    archive(&[
        ("xl/workbook.xml", &workbook),
        ("xl/_rels/workbook.xml.rels", &relations),
    ])
}

#[test]
fn sheets_without_a_part_end_when_the_time_is_up() {
    // The longest target that is followed, resolved again for every sheet.
    let data = sheets_without_a_part(5_000, &"a/".repeat(30_000));
    let cancel = Cancel::default();
    let remote = cancel.clone();
    let timer = std::thread::spawn(move || remote.cancel());
    let found = extract(&data, Format::Xlsx, &cancel);
    timer.join().expect("cancelled");
    assert_eq!(found, Err(Error::Cancelled));
}

#[test]
fn a_target_of_several_megabytes_is_not_followed() {
    let data = sheets_without_a_part(5_000, &"a/".repeat(2_000_000));
    let found = extract(&data, Format::Xlsx, &Cancel::default());
    assert!(matches!(found, Err(Error::Invalid(_))), "{found:?}");
}

#[test]
fn trees_that_are_alive_share_what_they_may_store() {
    let element = (0..100_000).fold(String::from("<e"), |mut all, n| {
        let _ = write!(all, r#" a{n}="""#);
        all
    }) + "/>";
    let source = format!("<r>{}</r>", element.repeat(6));
    let cancel = Cancel::default();
    let held = Held::default();
    let read = || {
        let mut context = Context {
            held: held.clone(),
            ..Context::new(Format::Xlsx, &cancel)
        };
        xml(&source, &mut context)
    };
    let first = read().expect("within the budget");
    assert_eq!(read().map(drop), Err(Stop::NodeLimit));
    drop(first);
    assert!(read().is_ok());
}

#[test]
fn a_search_for_the_end_of_a_group_looks_at_the_flag() {
    let cancel = Cancel::default();
    cancel.cancel();
    let source = br"{\rtf1 {\upr{\bin4 abcd}{\*\ud x}}}";
    assert_eq!(extract(source, Format::Rtf, &cancel), Err(Error::Cancelled));
}

const MATHML: &str = "http://www.w3.org/1998/Math/MathML";

/// An `.odt` whose one paragraph draws these objects.
fn formulas(drawn: &[&str], parts: &[(&str, &str)]) -> Vec<u8> {
    let objects = drawn.iter().fold(String::new(), |mut all, href| {
        let _ = write!(all, r#"<draw:object xlink:href="{href}"/>"#);
        all
    });
    let content = format!(
        r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:xlink="http://www.w3.org/1999/xlink"><office:body><office:text><text:p>{objects}</text:p></office:text></office:body></office:document-content>"#
    );
    let mut all = vec![("content.xml", content.as_str())];
    all.extend(parts);
    archive(&all)
}

#[test]
fn formulas_share_one_part_of_elements() {
    let formula = |name: &str| {
        let empty = "<mrow/>".repeat(150_000);
        format!(r#"<math xmlns="{MATHML}"><mi>{name}</mi>{empty}</math>"#)
    };
    let (first, second) = (formula("E"), formula("F"));
    let parts = [("A/content.xml", &*first), ("B/content.xml", &*second)];
    let data = formulas(&["A", "B", "A"], &parts);
    let found = extract(&data, Format::Odt, &Cancel::default());
    assert_eq!(found.as_deref(), Ok("E[Formula left out]E"));
}

#[test]
fn a_formula_drawn_many_times_is_not_searched_without_end() {
    let pages = "<page/>".repeat(100_000);
    let formula = format!(r#"<math xmlns="{MATHML}">{pages}</math>"#);
    let data = formulas(&["A"; 10], &[("A/content.xml", &formula)]);
    let found = extract(&data, Format::Odp, &Cancel::default()).expect("a notice");
    assert!(found.contains("truncated"), "{found}");
}

/// A book of one chapter, with this body.
fn book(body: &str) -> Vec<u8> {
    let chapter =
        format!(r#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body>{body}</body></html>"#);
    chapters(
        r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="a"/>"#,
        &[("a.xhtml", &chapter)],
    )
}

fn chapters(manifest: &str, spine: &str, parts: &[(&str, &str)]) -> Vec<u8> {
    let package =
        format!("<package><manifest>{manifest}</manifest><spine>{spine}</spine></package>");
    let container =
        r#"<container><rootfiles><rootfile full-path="p.opf"/></rootfiles></container>"#;
    let mut all = vec![("META-INF/container.xml", container), ("p.opf", &package)];
    all.extend(parts);
    archive(&all)
}

#[test]
fn a_long_chain_of_fallbacks_ends_when_the_time_is_up() {
    let manifest = (0..20_000).fold(String::new(), |mut all, n| {
        let _ = write!(all, r#"<item id="i{n}" fallback="i{}"/>"#, n + 1);
        all
    });
    let data = chapters(&manifest, &r#"<itemref idref="i0"/>"#.repeat(20_000), &[]);
    let cancel = Cancel::default();
    let remote = cancel.clone();
    let timer = std::thread::spawn(move || remote.cancel());
    let found = extract(&data, Format::Epub, &cancel);
    timer.join().expect("cancelled");
    assert_eq!(found, Err(Error::Cancelled));
}

/// Read anew at each name, this would take hours.
#[test]
fn a_style_of_many_addresses_is_read_once() {
    for piece in ["xurl(", "url( '", "url(("] {
        let style = format!("display:none !important;{}", piece.repeat(200_000));
        let data = book(&format!(r#"<p style="{style}">shown</p>"#));
        let found = extract(&data, Format::Epub, &Cancel::default()).expect("text");
        assert!(found.ends_with("shown"), "{found}");
    }
}

/// Parsing runs on a thread of the blocking pool, whose stack is 2 MiB.
#[test]
fn deep_text_boxes_and_tables_fit_on_a_parsing_thread() {
    let word = |levels: usize| {
        let open = "<w:tbl><w:tr><w:tc><w:p><w:r><w:pict><w:textbox><w:txbxContent>";
        let close = "</w:txbxContent></w:textbox></w:pict></w:r></w:p></w:tc></w:tr></w:tbl>";
        let body = format!(
            r#"<w:document xmlns:w="{W}"><w:body>{}<w:p><w:r><w:t>deep</w:t></w:r></w:p>{}</w:body></w:document>"#,
            open.repeat(levels),
            close.repeat(levels)
        );
        archive(&[("word/document.xml", &body)])
    };
    let slides = |levels: usize| {
        let open = "<draw:frame><draw:text-box><table:table><table:table-row><table:table-cell>";
        let close =
            "</table:table-cell></table:table-row></table:table></draw:text-box></draw:frame>";
        let body = format!(
            r#"<office:document-content xmlns:office="o" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:presentation><draw:page>{}<text:p>deep</text:p>{}</draw:page></office:presentation></office:body></office:document-content>"#,
            open.repeat(levels),
            close.repeat(levels)
        );
        archive(&[("content.xml", &body)])
    };
    let pages = |levels: usize| {
        let open = "<nav><table><tr><td>";
        let close = "</td></tr></table></nav>";
        book(&format!(
            "{}deep{}",
            open.repeat(levels),
            close.repeat(levels)
        ))
    };
    // A cell that holds a separator is quoted, each quote a call around the
    // next and twice as long, so the text ends a few levels in.
    let rows = |levels: usize, text: &str| {
        let open = format!("<mtable><mtr><mtd><mtext>{text}</mtext>");
        let close = "</mtd></mtr></mtable>";
        let math = format!(
            r#"<math xmlns="{MATHML}">{}{}</math>"#,
            open.repeat(levels),
            close.repeat(levels)
        );
        book(&math)
    };
    // As deep as is read, and far deeper, which is cut off.
    let cases = [
        (Format::Epub, pages(30)),
        (Format::Epub, pages(1_000)),
        (Format::Epub, rows(40, "deep")),
        (Format::Epub, rows(1_000, "deep")),
        (Format::Epub, rows(12, "deep;")),
        (Format::Epub, rows(40, "deep;")),
        (Format::Docx, word(15)),
        (Format::Docx, word(1_000)),
        (Format::Odp, slides(24)),
        (Format::Odp, slides(1_000)),
    ];
    let parsing = std::thread::Builder::new().stack_size(2 << 20);
    let thread = parsing
        .spawn(move || cases.map(|(format, data)| extract(&data, format, &Cancel::default())));
    let found = thread.expect("started").join().expect("no overflow");
    for (at, found) in found.iter().enumerate() {
        let text = found.as_deref().expect("text or a notice");
        let cut = text.contains("truncated");
        assert_eq!(cut, at % 2 == 1, "{at}: {text}");
        assert!(cut || text.contains("deep"), "{at}: {text}");
    }
}
